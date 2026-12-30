<script lang="ts">
  import { untrack } from 'svelte';
  import { render } from '../lib/md';
  import { app } from '../lib/store.svelte';
  import type { DiffFile, PullPage, Work } from '../lib/types';
  import { checking } from '../lib/state';
  import { Follow } from '../lib/follow.svelte';
  import { ago, many, model, money, stageName, standName, grab } from '../lib/words';
  import AskCard from './AskCard.svelte';
  import Files from './Files.svelte';
  import Icon from './Icon.svelte';
  import Opinion from './Opinion.svelte';
  import Sheet from './Sheet.svelte';
  import Steps from './Steps.svelte';

  type Tab = 'result' | 'steps' | 'files' | 'review';
  const w = $derived(app.works.find((x) => x.id === app.sel.agents));
  const log = $derived(w && app.logs[w.session]), r = $derived(w && app.checks[w.id]);
  const busy = $derived(!!w && ['queued', 'preparing', 'working', 'checking'].includes(w.stage));
  const asks = $derived(log?.asks ?? []);
  let tab = $state<Tab>('steps'), files = $state<DiffFile[] | null>(null), sheet = $state<'pull' | 'discard' | 'more' | 'push' | null>(null), onlyNew = $state(false);
  let note = $state(''), title = $state(''), body = $state(''), draft = $state(false), sending = $state(false), error = $state('');
  /** The agent's pull request is open, and it has done something since. */
  const more = $derived(!!w && w.pr_number > 0 && !w.over && w.stage !== 'opened');
  let page = $state<PullPage | null>(null), picks = $state<string[]>([]), checks = $state(false), conflicts = $state(false);
  const failing = $derived(page?.checks.filter((c) => c.state === 'bad') ?? []);
  const said = $derived([...(page?.said ?? [])].filter((s) => s.text.trim()).reverse().slice(0, 20));
  async function goOn() {
    sheet = 'more'; page = null; error = ''; body = '';
    const id = w!.id, since = w!.updated, p = await app.do<PullPage>('work_page', { id });
    if (!p || w?.id !== id) return;
    page = p;
    // What the project's own people said since the last push is what somebody most likely wants answered.
    picks = p.said.filter((s) => s.text.trim() && Date.parse(s.at) > since - 60000 && ['OWNER', 'MEMBER', 'COLLABORATOR'].includes(s.role)).map((s) => s.url);
    checks = p.checks.some((c) => c.state === 'bad');
    conflicts = p.pull.conflicts;
  }
  async function start() {
    if (sending || !(body.trim() || picks.length || (checks && failing.length) || conflicts)) return;
    sending = true; error = '';
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('go_on', { id: w!.id, what: { note: body, comments: $state.snapshot(picks), checks: checks && failing.length > 0, conflicts } });
      sheet = null;
    } catch (e) { error = String(e); }
    sending = false;
  }
  async function push() {
    if (sending || (w!.head === w!.pushed && !body.trim())) return;
    sending = true; error = '';
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const x = await invoke<Work>('push_more', { id: w!.id, answer: body });
      sheet = null;
      app.say(`Pull request #${x.pr_number} is up to date.`);
    } catch (e) { error = String(e); }
    sending = false;
  }
  const notes = $derived(w ? `lines:${w.id}` : ''), marks = $derived(w ? app.remarks(notes) : []);

  // Every stage, and how far this one is.
  const track: [string, string[]][] = [['Copy', ['queued', 'preparing']], ['Work', ['working']], ['Review', ['checking']], ['Your turn', ['ready', 'nothing', 'failed', 'stopped']], ['Pull request', ['opened']]];
  const at = $derived(w ? track.findIndex((t) => t[1].includes(w.stage)) : 0);

  /** What the agent does is read from its newest end, like a conversation. Every other page starts at its top. */
  const follow = new Follow();
  let box = $state<HTMLDivElement>();
  $effect.pre(() => { void [w?.id, tab]; untrack(() => box && (box.scrollTop = 0)); });
  const doing = $derived.by(() => { const p = log?.plan ?? [], n = p.findIndex((x) => x.status === 'doing'); return n < 0 ? '' : `Step ${n + 1} of ${p.length}: ${p[n].text}`; });

  let last = '', stage = '';
  $effect(() => {
    const id = w?.id ?? '', session = w?.session, s = w?.stage ?? '';
    if (id !== last) { last = id; stage = ''; files = null; onlyNew = false; sheet = null; note = ''; tab = ['ready', 'opened', 'nothing'].includes(s) ? 'result' : 'steps'; }
    if (id && s !== stage) {
      const from = stage;
      stage = s;
      if (from && s === 'ready') tab = 'result';
      if (from && s === 'checking' && tab === 'steps') tab = 'review';
      if (from && s === 'working') tab = 'steps';
      files = null;
      onlyNew = false;
      if (session) app.loadLog(id);
    }
  });
  // The answer for the other choice, or for another agent, can still be on its way.
  $effect(() => { if (tab !== 'files' || files || !w?.files.length) return; const { id, head } = w, only = onlyNew; app.do<DiffFile[]>('work_diff', { id, new: only }).then((f) => { if (w?.id === id && w.head === head && onlyNew === only) files = f ?? []; }); });

  function jump(path: string, line: number) { tab = 'files'; app.goto = { path, line }; }
  async function back() {
    // Remarks on lines of the change go along.
    const n = note, own = marks.map((m) => `- ${m.path}:${m.line}${m.end > m.line ? `-${m.end}` : ''}${m.old ? ' (a line you removed)' : ''}: ${m.text}${m.replace != null ? `\n  Write it like this:\n${m.replace}` : ''}`), key = notes;
    note = '';
    if ((await app.do('send_back', { id: w!.id, note: [n.trim(), own.length ? `About single lines:\n${own.join('\n')}` : ''].filter(Boolean).join('\n\n') })) === undefined) note = n; else app.keep(key, null);
  }
  function offer() { title = w!.pr_title; body = w!.pr_body; draft = false; error = ''; sheet = 'pull'; }
  async function open() {
    if (sending || !title.trim()) return;
    sending = true;
    error = '';
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const x = await invoke<Work>('open_pull', { id: w!.id, title, body, draft });
      sheet = null;
      app.say(`Pull request #${x.pr_number} is open.`);
      if (x.repo === app.name) app.load('pulls');
    } catch (e) { error = String(e); }
    sending = false;
  }
</script>

{#if !w}
  <div class="empty mid-page"><b>{app.works.length || app.teams.some((t) => t.people.some((p) => p.busy.some((b) => b.kind === 'agent'))) ? 'Choose an agent' : 'No agents yet'}</b>Give an issue to an agent, and you can watch here what it does, answer its questions, and decide about the result.</div>
{:else}
  <header>
    <div class="title"><h1 class="select">{w.title}</h1><button class="icon" title="Open the issue on GitHub" aria-label="Open the issue on GitHub" onclick={() => app.link(w.url)}><Icon name="link" /></button></div>
    <p class="by"><span>{w.feature ? 'Feature request' : 'Issue'} {w.repo}#{w.issue}</span>{#if w.files.length}<span class="n"><span class="ok">+{w.added}</span> <span class="bad">−{w.removed}</span></span>{/if}<span class="faint">{w.rp_thread ? `River Pilot · ${w.rp_thread.slice(0, 8)}` : w.model === 'river-pilot' ? 'River Pilot' : `${model(w.model)}${money(w.cost) ? `, ${money(w.cost)}` : ''}`}</span><span class="faint">{ago(w.updated)}</span>{#if w.stage === 'opened' && !w.over && checking[w.pr_checks]}{@const c = checking[w.pr_checks]}<span class="chip tone-{c[0]}"><Icon name={c[1]} size={12} />{c[2]}</span>{/if}{#if log?.trust && w.stage !== 'opened'}<span class="chip tone-wait"><Icon name="terminal" size={12} />{log.sites ? 'Runs commands without asking' : 'Runs commands without asking, except for websites'}</span><button class="link" onclick={() => app.do('trust', { session: w.session, on: false })}>Ask again</button>{/if}</p>
    <ol class="track" aria-label="Progress">{#each track as [name], i}<li class:done={i < at} class:now={i === at} class:pulse={i === at && busy} aria-current={i === at ? 'step' : undefined}><i></i>{name}</li>{/each}</ol>
    <div class="tabs" role="tablist">
      {#if w.report}<button role="tab" aria-selected={tab === 'result'} class:on={tab === 'result'} onclick={() => (tab = 'result')}>Result</button>{/if}
      <button role="tab" aria-selected={tab === 'steps'} class:on={tab === 'steps'} onclick={() => (tab = 'steps')}>Steps</button>
      {#if w.files.length}<button role="tab" aria-selected={tab === 'files'} class:on={tab === 'files'} onclick={() => (tab = 'files')}>Changes<small>{w.files.length}</small></button>{/if}
      {#if r}<button role="tab" aria-selected={tab === 'review'} class:on={tab === 'review'} onclick={() => (tab = 'review')}>Review<small>{r.state === 'done' ? r.findings.filter((f) => f.status !== 'dropped').length || '' : ''}</small></button>{/if}
    </div>
  </header>

  <div class="body" role="tabpanel" bind:this={box} use:follow.frame>
    {#if w.rp_waiting}<p class="trouble select"><Icon name="question" /><span>{w.rp_waiting} Answer in River Pilot, then click Go on to continue waiting.</span></p>{/if}
    {#if w.error && w.error !== w.rp_waiting}<p class="trouble select"><Icon name="warn" />{w.error}</p>{/if}
    {#if w.pr_news && w.stage === 'opened'}<p class="trouble"><Icon name={w.pr_news === 'Approved' ? 'check' : 'warn'} /><span>Pull request #{w.pr_number}: {w.pr_news.toLowerCase()}.</span></p>{/if}
    {#each w.notes as n}<p class="trouble soft select"><Icon name="warn" />{n}</p>{/each}
    {#if tab === 'result'}
      {#if w.stage === 'ready' && r?.state === 'done' && r.verdict && r.verdict.choice !== 'approve'}<p class="trouble soft"><Icon name="warn" /><span>The reviewers are not happy yet: {r.verdict.why} <button class="link" onclick={() => (tab = 'review')}>See why</button></span></p>{/if}
      {#if more && w.more}<h2 class="select">{w.more_title}</h2><div class="md">{@html render(w.more)}</div><h3 class="earlier">The pull request</h3>{/if}
      <h2 class="select">{w.pr_title}</h2>
      <div class="md">{@html render(w.files.length ? w.pr_body : w.pr_body.replace(/\s*Closes #\d+$/, ''))}</div>
      {#if w.ran.length}
        <section><h3>What really ran</h3><p class="faint">From the log, not from what the agent says.</p>
          <ul>{#each w.ran as x}<li><b class={x.ok ? 'ok' : 'bad'} title={x.ok ? 'Worked' : 'Failed'}>{x.ok ? '✓' : '✕'}</b><span><span class="select mono">{x.command}</span>{#if x.about}<small>{x.about}{x.ok ? '' : `, exit code ${x.exit ?? 'unknown'}`}</small>{/if}</span></li>{/each}</ul></section>
      {:else if w.rp_thread}<p class="soft">Ran in River Pilot thread {w.rp_thread.slice(0, 8)}. Check River Pilot for its command log.</p>
      {:else}<p class="soft">It ran no commands, so nothing was tested.</p>{/if}
    {:else if tab === 'files'}
      {#if more && w.head !== w.pushed}<div class="seg" role="radiogroup" aria-label="Which changes"><button role="radio" aria-checked={!onlyNew} class:on={!onlyNew} onclick={() => { onlyNew = false; files = null; }}>Everything</button><button role="radio" aria-checked={onlyNew} class:on={onlyNew} onclick={() => { onlyNew = true; files = null; }}>Not on GitHub yet</button></div>{/if}
      {#if files}<Files {files} findings={r?.findings ?? []} repo={w.repo} before={onlyNew ? w.pushed : w.from} after={w.head} notes={busy || w.stage === 'opened' ? undefined : notes} />{:else}<p class="faint pulse">Loading</p>{/if}
    {:else if tab === 'review' && r}<Opinion {r} look={r.state === 'running' ? 'running' : 'fresh'} {jump} work />{#if r.error}<p class="bad select">{r.error}</p>{/if}
    {:else}
      {#key w.id}<div class="talk" use:follow.content>
      {#if log?.plan.length}<ul class="plan">{#each log.plan as p}<li class={p.status}><i></i>{p.text}</li>{/each}</ul>{/if}
      {#if log}<Steps entries={log.entries} running={log.running} text={log.text} dir={w.dir} />{/if}
      {#if asks[0]}<p class="end wait" role="status"><Icon name="question" size={14} />It waits for your answer</p>{:else if busy}<p class="end faint" role="status"><span class="pulse">{stageName[w.stage]}</span>{#if doing}<span class="cut" title={doing}>{doing}</span>{:else if w.rp_thread}<span class="cut select">River Pilot thread {w.rp_thread}</span>{/if}</p>{:else if !log && w.rp_thread}<p class="faint select">River Pilot thread {w.rp_thread}. Open River Pilot to see steps, commands, and approvals.</p>{:else if !log}<p class="faint">There are no steps yet.</p>{/if}
      </div>{/key}
    {/if}
  </div>
  <div class="over">{#if tab === 'steps' && follow.away}<button class="btn small newest" onclick={follow.down}><Icon name="down" size={13} />Newest</button>{/if}</div>
  {#if asks[0]}{#key asks[0].id}<AskCard ask={asks[0]} session={w.session} more={asks.length - 1} />{/key}{/if}

  <footer>
    {#if w.stage === 'opened'}<span class="grow soft">{w.over ? `Pull request #${w.pr_number} is ${w.over}. The agent's copy is ${w.notes.length ? 'still here' : 'gone'}.` : `Pull request #${w.pr_number} is open${w.head_repo && w.head_repo !== w.repo ? `, with its branch in ${w.head_repo}` : ''}.`}</span><button class="btn" onclick={() => (sheet = 'discard')}>Clean up</button>
      {#if !w.over}<button class="btn" class:main={['Changes are asked for', 'Its checks fail', 'It conflicts with its base branch'].includes(w.pr_news)} title="Let the agent answer comments, repair checks, or change something" onclick={goOn}><Icon name="bolt" size={14} />Continue</button>{/if}
      <button class="btn" class:main={!w.pr_news || w.pr_news === 'Approved'} onclick={() => { if (w.repo === app.name) { app.go('pulls'); app.openPull(w.pr_number); } else app.link(w.pr_url); }}>Show it</button>
    {:else}
      {#if !busy || w.stage === 'working'}
        <form onsubmit={(e) => { e.preventDefault(); if (note.trim() || marks.length) back(); }}><input class="field" bind:value={note} placeholder={w.stage === 'working' ? 'Tell the agent something' : 'What should it change?'} aria-label="Note for the agent" />{#if note.trim() || marks.length}<button class="btn">{w.stage === 'working' ? 'Send' : marks.length ? `Send back with ${many(marks.length, 'remark')}` : 'Send back'}</button>{/if}</form>
      {:else}<span class="grow soft">{stageName[w.stage]}</span>{/if}
      {#if busy}<button class="btn" onclick={() => app.do('stop', { id: w.id })}><Icon name="stop" size={13} />Stop</button>
      {:else}
        <button class="icon" title="Open its folder" aria-label="Open its folder" onclick={() => app.do('open_folder', { id: w.id })}><Icon name="folder" /></button>
        <button class="btn quiet" onclick={() => (sheet = 'discard')}>Throw away</button>
        {#if w.stage === 'stopped' || w.stage === 'failed'}<button class="btn" onclick={back}>Go on</button>{/if}
        {#if more}<button class="btn" class:main={w.stage === 'ready'} onclick={() => { body = w.more; error = ''; sheet = 'push'; }}><Icon name="pull" size={14} />{w.head !== w.pushed ? `Push to #${w.pr_number}` : `Answer on #${w.pr_number}`}</button>
        {:else if w.files.length}<button class="btn" class:main={w.stage === 'ready'} onclick={offer}><Icon name="pull" size={14} />Open pull request</button>{/if}
      {/if}
    {/if}
  </footer>

  {#if sheet === 'pull'}
    <Sheet label="Open pull request" close={() => (sheet = null)} send={open} away={false}>
      <h2>Open a pull request</h2><p class="soft" style="margin: 2px 0 13px">{w.repo}, from <span class="mono">{w.branch}</span> into <span class="mono">{w.base}</span></p>
      <input class="field" bind:value={title} aria-label="Title" /><textarea class="field" rows="12" bind:value={body} aria-label="Description" style="margin-top: 9px"></textarea>
      <button class="check" role="switch" aria-checked={draft} style="margin-top: 8px" onclick={() => (draft = !draft)}><i class="sw" class:on={draft}></i><span>As a draft</span></button>
      {#if error}<p class="bad select" role="alert">{error}</p>{/if}
      <div class="acts" style="margin-top: 13px"><button class="btn main" disabled={sending || !title.trim()} onclick={open}>{sending ? 'Pushing the branch' : 'Open pull request'}</button><button class="btn" onclick={() => (sheet = null)}>Cancel</button><span class="faint grow">This pushes the branch to GitHub as {app.account.user}.</span></div>
    </Sheet>
  {:else if sheet === 'more'}
    <Sheet label="Continue" close={() => (sheet = null)} send={start} away={false}>
      <h2>What should the agent do now?</h2><p class="soft" style="margin: 2px 0 13px">Pull request #{w.pr_number}, {w.pr_title}</p>
      <textarea class="field" rows="3" use:grab bind:value={body} placeholder="Tell it in your own words (optional)" aria-label="Note for the agent"></textarea>
      {#if !page}<p class="faint pulse" style="margin-top: 12px">Looking at the pull request</p>
      {:else}
        {#if failing.length}<button class="check" role="switch" aria-checked={checks} style="margin-top: 9px" onclick={() => (checks = !checks)}><i class="sw" class:on={checks}></i><span>Repair the failed checks<small>{failing.map((c) => c.name).join(', ')}</small></span></button>{/if}
        {#if page.pull.conflicts}<button class="check" role="switch" aria-checked={conflicts} onclick={() => (conflicts = !conflicts)}><i class="sw" class:on={conflicts}></i><span>Solve the conflicts with {w.base}</span></button>{/if}
        {#if said.length}<h3 class="earlier">Answer these comments</h3><div class="picks">{#each said as s (s.url + s.at)}<label><input type="checkbox" checked={picks.includes(s.url)} onchange={() => (picks = picks.includes(s.url) ? picks.filter((x) => x !== s.url) : [...picks, s.url])} /><span><b>{s.author}</b> <small>{ago(s.at)}{s.path ? `, ${s.path}${s.line ? `:${s.line}` : ''}` : ''}</small><span class="said">{s.text}</span></span></label>{/each}</div>
        {:else}<p class="faint" style="margin-top: 11px">Nobody has said anything there yet.</p>{/if}
      {/if}
      {#if error}<p class="bad select" role="alert">{error}</p>{/if}
      <div class="acts" style="margin-top: 15px"><button class="btn main" disabled={sending || !(body.trim() || picks.length || (checks && failing.length) || conflicts)} onclick={start}>Start</button><button class="btn" onclick={() => (sheet = null)}>Cancel</button><span class="faint grow">You see the result before anything is pushed.</span></div>
    </Sheet>
  {:else if sheet === 'push'}
    <Sheet label="Push" close={() => (sheet = null)} send={push} away={false}>
      <h2>{w.head !== w.pushed ? 'Push the new commits' : 'Post the answer'}</h2><p class="soft" style="margin: 2px 0 13px">Pull request #{w.pr_number}, branch <span class="mono">{w.branch}</span></p>
      <textarea class="field" rows="9" bind:value={body} aria-label="Answer" placeholder="No comment, only the commits"></textarea>
      {#if error}<p class="bad select" role="alert">{error}</p>{/if}
      <div class="acts" style="margin-top: 13px"><button class="btn main" disabled={sending || (w.head === w.pushed && !body.trim())} onclick={push}>{sending ? 'Sending' : w.head !== w.pushed ? 'Push' : 'Post'}</button><button class="btn" onclick={() => (sheet = null)}>Cancel</button><span class="faint grow">{body.trim() ? `The text is posted as a comment by ${app.account.user}.` : 'Nothing is posted besides the commits.'}</span></div>
    </Sheet>
  {:else if sheet === 'discard'}
    <Sheet label="Throw away" close={() => (sheet = null)} width={450}>
      <h2>{w.stage === 'opened' ? 'Clean up this agent?' : 'Throw this work away?'}</h2>
      <p class="soft" style="margin: 7px 0 17px">{w.stage === 'opened' ? 'Its copy of the repository and its steps are deleted here. The pull request on GitHub stays.' : `Its copy of the repository${w.files.length ? `, with changes in ${many(w.files.length, 'file')},` : ''} is deleted for good. ${w.stage !== 'queued' ? 'The issue on GitHub stays as it is.' : ''}`}</p>
      <div class="acts"><button class="btn danger" onclick={() => { app.do('discard', { id: w.id }); sheet = null; }}>{w.stage === 'opened' ? 'Clean up' : 'Throw away'}</button><button class="btn" use:grab onclick={() => (sheet = null)}>Keep it</button></div>
    </Sheet>
  {/if}
{/if}

<style>
  .over { position: relative; flex: none; height: 0; z-index: 3; } .newest { position: absolute; right: 26px; bottom: 12px; background: var(--float); box-shadow: var(--shadow); } .newest:hover { background: var(--hover); }
  .end { display: flex; gap: 12px; margin-top: 9px; min-width: 0; } .end .pulse { flex: none; } .wait { color: var(--act); font-weight: 600; align-items: center; gap: 7px; }
  .mid-page { margin: auto; max-width: 420px; }
  .track { display: flex; list-style: none; margin: 3px 0 12px; padding: 0; } .track li { position: relative; flex: 1; padding-top: 15px; color: var(--faint); font-size: 0.93em; } .track i { position: absolute; left: 0; top: 3px; width: 8px; height: 8px; border-radius: 50%; border: 1.5px solid var(--line-strong); background: var(--bg); z-index: 1; } .track li:not(:last-child)::before { content: ''; position: absolute; left: 8px; right: 0; top: 6.5px; height: 1.5px; background: var(--line-strong); }
  .track .done { color: var(--soft); } .track .done i { background: var(--soft); border-color: var(--soft); } .track .done::before { background: var(--soft) !important; } .track .now { color: var(--text); font-weight: 600; } .track .now i { background: var(--accent); border-color: var(--accent); }
  .trouble { display: flex; gap: 9px; margin-bottom: 13px; overflow-wrap: anywhere; } .trouble :global(svg) { color: var(--mid); flex: none; margin-top: 3px; }
  h2 { font-size: 1.2em; margin-bottom: 9px; } .md { max-width: 82ch; } section { margin-top: 20px; } h3 { font-size: 1.08em; } section ul { list-style: none; margin: 8px 0 0; padding: 0; } section li { display: flex; gap: 11px; padding: 6px 0; border-top: 1px solid var(--line); } section li > span { min-width: 0; white-space: pre-wrap; overflow-wrap: anywhere; } section small { display: block; color: var(--faint); }
  .earlier { margin: 17px 0 6px; font-size: 1em; color: var(--soft); } .picks { max-height: 260px; overflow: auto; border: 1px solid var(--line); border-radius: var(--radius); } .picks label { display: flex; gap: 10px; padding: 8px 12px; } .picks label + label { border-top: 1px solid var(--line); } .picks label:hover { background: var(--hover); } .picks input { accent-color: var(--brand); margin-top: 4px; } .picks b { font-weight: 550; } .picks small { color: var(--faint); } .said { display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; color: var(--soft); overflow-wrap: anywhere; }
  .seg { display: inline-flex; border: 1px solid var(--line-strong); border-radius: 7px; overflow: hidden; margin-bottom: 14px; } .seg button { height: 29px; padding: 0 13px; color: var(--soft); } .seg .on { background: var(--press); color: var(--text); font-weight: 550; }
  .plan { list-style: none; margin: 0 0 15px; padding: 11px 15px; border: 1px solid var(--line); border-radius: 9px; } .plan li { display: flex; align-items: center; gap: 10px; padding: 2px 0; color: var(--soft); } .plan i { width: 9px; height: 9px; border-radius: 50%; border: 1.5px solid var(--line-strong); flex: none; } .plan .done { color: var(--faint); } .plan .done i { background: var(--faint); border-color: var(--faint); } .plan .doing { color: var(--text); } .plan .doing i { border-color: var(--text); background: var(--text); }
  form { display: flex; gap: 8px; flex: 1 1 220px; }
</style>
