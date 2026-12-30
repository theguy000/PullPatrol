<script lang="ts">
  import { untrack } from 'svelte';
  import { app } from '../lib/store.svelte';
  import type { Work } from '../lib/types';
  import { many, model, grab } from '../lib/words';
  import Sheet from './Sheet.svelte';
  const c = untrack(() => app.settings!.choices);
  let assign = $state(c.assign), tell = $state(c.tell_issue), mode = $state('auto'), note = $state(''), busy = $state(false), error = $state('');
  const items = $derived(app.claims.map((n) => app.issues?.items.find((i) => i.number === n) ?? (app.issue?.issue.number === n ? app.issue.issue : { number: n, title: '' })));
  const fork = $derived(!['ADMIN', 'MAINTAIN', 'WRITE'].includes(app.repo?.permission ?? ''));
  /** Work that is being done already. */
  const others = $derived(app.claims.flatMap((n) => { const m = app.mates('agent', n)[0], pull = app.issues?.items.find((i) => i.number === n)?.pulls[0]; return [...(m ? [`An agent of ${m.name} works on #${n} already.`] : []), ...(pull ? [`Pull request #${pull} is open for #${n} already.`] : [])]; }));
  const close = () => (app.sheet = null);
  async function go() {
    if (busy) return;
    busy = true;
    error = '';
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const w = await invoke<Work[]>('claim', { repo: app.name, claim: { numbers: $state.snapshot(app.claims), assign, tell, note, mode } });
      close();
      app.sel.agents = w[0].id;
      app.go('agents');
    } catch (e) { error = String(e); }
    busy = false;
  }
</script>

<Sheet label="Give to an agent" {close} send={go} away={!note.trim()}>
  <h2>{items.length === 1 ? 'Give this issue to an agent' : `Give ${items.length} issues to agents`}</h2>
  <ul>{#each items as i}<li><span class="faint">#{i.number}</span> {i.title}</li>{/each}</ul>
  <p class="soft">{items.length === 1 ? 'The agent works' : `Each agent works on one issue, ${app.settings!.choices.agents} at a time,`} in a fresh copy of the repository. It shows the problem with a test, fixes it, and runs the project's checks. {app.settings!.choices.self_review ? 'Then the three reviewers look at the result.' : ''} You decide whether it becomes a pull request.</p>
  {#each others as o}<p class="mid" role="note">{o}</p>{/each}
  <textarea class="field" rows="3" use:grab bind:value={note} placeholder={items.length === 1 ? 'Anything it should know? (optional)' : 'Anything they should know? (optional)'} aria-label="Note for the agent"></textarea>
  <h3>On GitHub, right away</h3>
  <button class="check" role="switch" aria-checked={assign} onclick={() => (assign = !assign)}><i class="sw" class:on={assign}></i><span>Assign {items.length === 1 ? 'the issue' : 'the issues'} to me<small>Others see that someone is on it</small></span></button>
  <button class="check" role="switch" aria-checked={tell} onclick={() => (tell = !tell)}><i class="sw" class:on={tell}></i><span>Post the comment “I'm working on this.”</span></button>
  {#if !c.use_river_pilot}
  <h3>Commands</h3>
  <div class="modes" role="radiogroup" aria-label="Commands">
    <button role="radio" aria-checked={mode === 'auto'} class:on={mode === 'auto'} onclick={() => (mode = 'auto')}><b>Ask before risky ones</b><small>Tests and builds run by themselves</small></button>
    <button role="radio" aria-checked={mode === 'ask'} class:on={mode === 'ask'} onclick={() => (mode = 'ask')}><b>Ask before every one</b><small>For projects you don't trust yet</small></button>
  </div>
  {/if}
  <p class="faint foot">The agent runs code from this repository on your computer, with your rights. {fork ? "You can't push here, so a pull request would come from your own fork." : ''} {c.use_river_pilot ? 'It runs in its own River Pilot thread.' : `It uses ${model(app.settings!.choices.work_model || app.settings!.model)}.`}</p>
  {#if error}<p class="bad select" role="alert">{error}</p>{/if}
  <div class="acts"><button class="btn main" disabled={busy} onclick={go}>{busy ? 'Starting' : items.length === 1 ? 'Start' : `Start ${many(items.length, 'agent')}`}</button><button class="btn" onclick={close}>Cancel</button></div>
</Sheet>

<style>
  ul { list-style: none; margin: 7px 0 12px; padding: 0; max-height: 150px; overflow: auto; } li { padding: 2px 0; } textarea { margin-top: 13px; } h3 { font-size: 1em; margin: 15px 0 3px; } .check { width: 100%; }
  .modes { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; margin: 6px 0 13px; } .modes button { padding: 9px 13px; border: 1px solid var(--line-strong); border-radius: var(--radius); } .modes button:hover { background: var(--hover); } .modes .on { border-color: var(--accent); background: var(--accent-wash); }
  .modes b { display: block; font-weight: 600; } .modes small { color: var(--soft); font-size: 0.94em; } .foot { font-size: 0.93em; margin-bottom: 14px; }
</style>
