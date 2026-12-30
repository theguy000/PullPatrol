import type { Choice, Issue, Pull, Review, Triage, Work } from './types';
import { ago, lookIssue, look, nextName, standName } from './words';
import { problems } from './problems';

/** What a colour means, everywhere: blue is news, purple is a decision of yours, green can be merged, red has to be fixed, amber waits for somebody, plain is untouched, grey is quiet or an AI at work. */
export type Tone = 'news' | 'act' | 'good' | 'bad' | 'wait' | 'new' | 'calm';
/** How something stands: its sign, its stage and the part of that where it belongs, and what to say about it. */
export interface Standing { id: string; group: string; part: string; tone: Tone; icon: string; text: string; more: string }

/** The sign of each state. No colour stands alone: each has a shape and words too. */
export const signs: Record<string, [Tone, string]> = {
  back: ['news', 'commit'], news: ['news', 'commit'], again: ['news', 'commit'], replied: ['news', 'comment'], answer: ['news', 'comment'],
  asked: ['act', 'eye'], decide: ['act', 'eye'], question: ['act', 'question'], ready: ['act', 'bolt'], nothing: ['act', 'bolt'], ask: ['act', 'comment'], discuss: ['act', 'question'], close: ['act', 'archive'],
  merge: ['good', 'merge'], work: ['good', 'play'],
  changes: ['bad', 'diff'], checks: ['bad', 'close'], conflict: ['bad', 'split'], fix: ['bad', 'pencil'], failed: ['bad', 'warn'],
  waiting: ['wait', 'clock'], new: ['new', 'pull'], issue: ['new', 'issue'], draft: ['calm', 'draft'], agent: ['calm', 'bolt'], taken: ['wait', 'pull'], person: ['wait', 'person'],
  handed: ['act', 'person'], queue: ['calm', 'clock'], reading: ['calm', 'eye'], merged: ['act', 'merge'], closed: ['calm', 'closed'], shut: ['calm', 'check'],
};
/** `at` is the stage, and after a slash the part of it. */
const stand = (id: string, at: string, text: string, more = ''): Standing => ({ id, group: at.split('/')[0], part: at.split('/')[1] ?? '', text, more, tone: signs[id][0], icon: signs[id][1] });

/** What the project's own build server says about the newest commit. */
export const checking: Record<string, [Tone, string, string]> = { run: ['wait', 'clock', 'Being checked'], bad: ['bad', 'close', 'Checks fail'], ok: ['good', 'check', 'Checks pass'] };

/** A place in the life of something. Everything is in exactly one, and that one is split into parts where people look for different things.
    What an AI is reading or will read stays where it is, and is shown once more `across` all of them. */
export interface Stage { id: string; name: string; tone: Tone; across?: boolean; /** What this and the next ones have in common. */ head?: string; /** What to say when it is empty. */ none: string; parts: [string, string, Tone][] }
const byChecks: Stage['parts'] = [['ok', 'Checks pass', 'good'], ['none', 'No checks', 'new'], ['run', 'Still being checked', 'wait'], ['bad', 'Checks fail', 'bad']];

/** The stages of each list, in the order in which something goes through them. */
const atWork = (now: string, none: string): Stage[] => [
  { id: 'now', name: now, tone: 'calm', across: true, head: 'AI at work', none, parts: [] },
  { id: 'queue', name: 'Review queue', tone: 'calm', across: true, none: 'Nothing waits for a reviewer.', parts: [] },
];
export const stages: Record<'pulls' | 'issues' | 'agents' | 'inbox', Stage[]> = {
  pulls: [
    ...atWork('Being reviewed', 'No AI is reading a pull request right now.'),
    { id: 'review', name: 'To review', tone: 'new', head: 'Your turn', none: 'Everything has been reviewed.', parts: byChecks },
    { id: 'decide', name: 'Your decision', tone: 'act', none: 'No review waits for your decision.', parts: byChecks },
    { id: 'delivered', name: 'Delivered', tone: 'news', head: 'Changes asked for', none: 'Nobody has pushed new commits after a request for changes.', parts: byChecks },
    { id: 'undelivered', name: 'Not delivered yet', tone: 'wait', none: 'Nobody owes you changes.', parts: [['words', 'Answered, no commits', 'news'], ['open', 'Nothing new yet', 'wait'], ['said', 'Only commented on', 'calm']] },
    { id: 'merge', name: 'Ready to merge', tone: 'good', head: 'Approved', none: 'Nothing is ready to be merged.', parts: [] },
    { id: 'held', name: 'Held up', tone: 'wait', none: 'Nothing that is approved is held up.', parts: [['bad', 'Checks fail', 'bad'], ['conflict', 'Conflicts', 'bad'], ['run', 'Still being checked', 'wait'], ['other', 'Waiting for somebody else', 'wait']] },
    { id: 'mine', name: 'Your own', tone: 'calm', head: 'Also open', none: 'You have no open pull requests here.', parts: [['turn', 'You have to do something', 'bad'], ['merge', 'Ready to merge', 'good'], ['new', 'Not reviewed yet', 'new'], ['wait', 'Waiting for others', 'wait'], ['draft', 'Drafts', 'calm']] },
    { id: 'draft', name: 'Drafts', tone: 'calm', none: 'Nobody has a draft here.', parts: [] },
  ],
  issues: [
    ...atWork('Being read', 'No AI is reading an issue right now.'),
    { id: 'new', name: 'New', tone: 'new', head: 'Your turn', none: 'Every issue has an answer.', parts: [] },
    { id: 'answer', name: 'Needs your answer', tone: 'news', none: 'Nobody waits for an answer from you.', parts: [['reply', 'Somebody wrote', 'news'], ['decide', 'The AI suggests a next step', 'act']] },
    { id: 'ready', name: 'Ready to work on', tone: 'good', none: 'No issue is ready to be worked on. Let the AI read the new ones.', parts: [] },
    { id: 'busy', name: 'Being worked on', tone: 'calm', head: 'On their way', none: 'Nobody works on an issue.', parts: [['agents', 'Your agents', 'calm'], ['team', "Your team's agents", 'calm'], ['people', 'Somebody has it', 'wait']] },
    { id: 'pull', name: 'Has a pull request', tone: 'wait', none: 'No open pull request solves an issue.', parts: [] },
    { id: 'wait', name: 'Waits for author', tone: 'wait', none: 'No author owes you an answer.', parts: [] },
  ],
  agents: [
    { id: 'turn', name: 'Needs you', tone: 'act', none: 'No agent waits for you.', parts: [['ask', 'Waits for your answer', 'act'], ['trouble', "Couldn't go on", 'bad']] },
    { id: 'ready', name: 'Result to look at', tone: 'act', none: 'There is no finished work to look at.', parts: [] },
    { id: 'busy', name: 'At work', tone: 'calm', none: 'None of your agents is at work.', parts: [['now', 'Working now', 'calm'], ['queue', 'Waiting for a free place', 'calm']] },
    { id: 'open', name: 'Pull request open', tone: 'good', none: 'No agent has an open pull request.', parts: [['news', 'Needs something', 'bad'], ...byChecks] },
    { id: 'over', name: 'Finished', tone: 'calm', none: 'Nothing is finished yet.', parts: [] },
    { id: 'team', name: "Your team's agents", tone: 'calm', none: 'Nobody in your team has an agent at work.', parts: [] },
  ],
  inbox: [{ id: 'all', name: 'Needs you', tone: 'act', none: '', parts: [['agents', 'Your agents wait', 'act'], ['handed', 'Handed to you', 'act'], ['decide', 'Your decision', 'act'], ['delivered', 'Delivered', 'news'], ['words', 'Answered, no commits', 'news'], ['review', 'To review', 'new'], ['yours', 'Fix your pull requests', 'bad'], ['merge', 'Ready to merge', 'good'], ['answers', 'Needs your answer', 'news'], ['new', 'Not looked at yet', 'new']] }],
};

/** How many commits came after this one. Zero if nobody can say, because the branch was rewritten. */
export const after = (p: Pull, sha: string) => { const i = p.recent.findLastIndex((c) => c.sha === sha); return i < 0 ? 0 : p.recent.length - 1 - i; };
export const commits = (n: number) => (n === 1 ? '1 new commit' : n ? `${n} new commits` : 'New commits');
const low = (s: string) => s[0].toLowerCase() + s.slice(1);
/** The newest request for changes by somebody with a say in the project. */
export const wanted = (p: Pull) => p.opinions.filter((w) => w.what === 'changes').sort((a, b) => b.at.localeCompare(a.at))[0];
const pushed = (p: Pull) => { const c = p.recent.at(-1); return c ? `Newest commit: ${ago(c.at)}.` : ''; };

/** How a pull request stands, seen by the signed-in account. `push` means it may merge. */
export function standing(p: Pull, r: Review | undefined, push: boolean): Standing {
  if (p.state === 'merged') return stand('merged', 'over', 'Merged', `This is part of ${p.base} now.`);
  if (p.state === 'closed') return stand('closed', 'over', 'Closed', 'It was closed without being merged.');
  const seen = look(r, p), n = p.reviewed && p.reviewed !== p.head ? after(p, p.reviewed) : -1, want = wanted(p), checks = p.checks || 'none';
  const found = seen === 'fresh' ? problems(r).length : 0, likes = seen === 'fresh' && r!.verdict?.choice === 'approve' && !r!.error;
  if (p.draft) return stand('draft', p.mine ? 'mine/draft' : 'draft', 'Draft', p.mine ? 'Nobody is asked to look at it before you mark it as ready.' : `${p.author} is still working on it.`);
  /** With a review of this very version there is something to decide. Without one it has to be reviewed first. */
  const next = `${seen === 'fresh' ? 'decide' : 'review'}/${checks}`;
  const approved = () => {
    const by = p.opinions.filter((w) => w.what === 'approved').map((w) => w.by).join(' and ') || 'Somebody', more = `${by} approved it.`;
    const at = (part: string) => (p.mine ? `mine/${part === 'other' || part === 'run' ? 'wait' : 'turn'}` : `held/${part}`);
    if (p.checks === 'bad') return stand(p.mine ? 'checks' : 'waiting', at('bad'), 'Approved, but checks fail', more);
    if (p.conflicts) return stand(p.mine ? 'conflict' : 'waiting', at('conflict'), `Approved, but it conflicts with ${p.base}`, more);
    if (p.checks === 'run') return stand('waiting', at('run'), 'Approved, still being checked', more);
    return push ? stand('merge', p.mine ? 'mine/merge' : 'merge', 'Approved, ready to merge', more) : stand('waiting', at('other'), 'Approved, waiting to be merged', more);
  };
  if (p.mine) {
    if (p.decision === 'changes') {
      if (want && want.head !== p.head && want.head) return stand('waiting', 'mine/wait', `Waiting for ${want.by} to look again`, `You pushed ${low(commits(after(p, want.head)))} after the request for changes. ${pushed(p)}`);
      return stand('changes', 'mine/turn', want ? `${want.by} asked for changes` : 'Changes are asked for', want ? `That was ${ago(want.at)}, and nothing was pushed since.` : '');
    }
    if (p.checks === 'bad' && p.decision !== 'approved') return stand('checks', 'mine/turn', 'Checks fail', 'It can be merged once they pass.');
    if (p.conflicts && p.decision !== 'approved') return stand('conflict', 'mine/turn', `Conflicts with ${p.base}`, `Take ${p.base} into your branch and solve them.`);
    if (p.decision === 'approved') return approved();
    if (seen === 'old') return stand('again', 'mine/turn', `${commits(after(p, r!.head))} since the AI looked`, 'Let it check them to see what is solved.');
    if (seen === 'fresh' && !likes) return stand('fix', 'mine/turn', found ? `The AI found ${found === 1 ? 'a problem' : `${found} problems`}` : 'The AI is not sure about it', 'Copy the problems for the AI that writes your code, or fix them yourself.');
    if (p.decision === 'waiting') return stand('waiting', 'mine/wait', 'Waiting for a review', 'The project wants somebody else to approve it.');
    if (likes) return p.checks === 'run' ? stand('waiting', 'mine/wait', 'Still being checked', 'The AI would approve it.') : push ? stand('merge', 'mine/merge', 'Nothing stands against merging', 'The AI would approve it, and nobody asked for changes.') : stand('waiting', 'mine/wait', 'Waiting to be merged');
    return stand('new', 'mine/new', 'Not reviewed yet', 'Let the AI look at it before others do.');
  }
  if (n >= 0 && p.my_word === 'changes') return stand('back', `delivered/${checks}`, `${p.author} pushed ${low(commits(n))} after your request`, `You asked for changes ${ago(p.my_word_at)}. ${pushed(p)}`);
  if (p.asked) return stand('asked', next, 'Your review is asked for', n >= 0 ? `There ${n === 1 ? 'is 1 new commit' : `are ${low(commits(n))}`} since your last one.` : '');
  if (n >= 0) return stand('news', next, `${commits(n)} since your review`, `You ${p.my_word === 'approved' ? 'approved' : 'commented on'} an older version ${ago(p.my_word_at)}. ${pushed(p)}`);
  if (p.my_word === 'changes' && p.decision !== 'approved') {
    if (p.last_by === p.author && p.last_at > p.my_word_at) return stand('replied', 'undelivered/words', `${p.author} answered your request`, `They wrote ${ago(p.last_at)}. There are no new commits yet.`);
    return stand('waiting', 'undelivered/open', `You asked for changes ${ago(p.my_word_at)}`, 'Nothing was pushed since.');
  }
  if (p.decision === 'approved') return approved();
  if (p.decision === 'changes' && want) return want.head && want.head !== p.head
    ? stand('back', `delivered/${checks}`, `${p.author} pushed ${low(commits(after(p, want.head)))} after ${want.by}'s request`, pushed(p))
    : stand('waiting', 'undelivered/open', `${want.by} asked for changes ${ago(want.at)}`, 'Nothing was pushed since.');
  if (p.my_word) return p.my_word === 'approved' ? stand('waiting', 'held/other', 'You approved it', 'It waits for somebody else.') : stand('waiting', 'undelivered/said', `You commented ${ago(p.my_word_at)}`, `Waiting for ${p.author}.`);
  if (seen === 'old') return stand('again', next, `${commits(after(p, r!.head))} since the AI looked`, 'Let it check them to see what is solved.');
  if (seen === 'fresh') return r!.sent.length ? stand('waiting', 'undelivered/said', `Waiting for ${p.author}`, 'You have answered.') : stand('decide', next, 'Your decision is missing', r!.by ? `${r!.by} let the AI review it. What you think counts.` : 'The AI is done. What you think counts.');
  return stand('new', next, 'Nobody has looked at it yet', p.newcomer ? `It is the first one from ${p.author} here.` : '');
}

/** How an issue stands. `w` is the agent that has it, `me` the signed-in account, `mate` the teammate whose agent has it. */
export function issueStanding(i: Issue, t: Triage | undefined, w: Work | undefined, me: string, mate = ''): Standing {
  if (i.state === 'closed') return stand('shut', 'over', 'Closed');
  const fresh = lookIssue(t) === 'fresh' ? t! : undefined, other = !!i.last_by && i.last_by !== me && (i.mine || !['OWNER', 'MEMBER', 'COLLABORATOR'].includes(i.last_role));
  if (w && !w.over) {
    if (['ready', 'nothing', 'failed', 'stopped'].includes(w.stage)) return stand(w.stage === 'failed' ? 'failed' : 'ready', 'busy/agents', `Agent: ${standName(w).toLowerCase()}`);
    return w.stage === 'opened' ? stand('agent', 'pull', `Pull request #${w.pr_number} is open`) : stand('agent', 'busy/agents', standName(w));
  }
  if (i.pulls.length) return stand('taken', 'pull', `Pull request #${i.pulls[0]} is open for it`);
  if (mate) return stand('agent', 'busy/team', `An agent of ${mate} works on it`);
  const next = fresh && !fresh.sent.length && !(other && i.updated > fresh.seen) ? fresh.next : '';
  if (next === 'work') return stand('work', 'ready', nextName.work);
  if (next) return stand(next, 'answer/decide', nextName[next] ?? 'Needs a decision from you');
  if (other) return stand('answer', 'answer/reply', i.mine ? `${i.last_by} has answered you` : `${i.last_by} wrote last`);
  if (i.assignees.length && !i.assignees.includes(me)) return stand('person', 'busy/people', `${i.assignees.join(', ')} has it`);
  if (i.last_by || i.mine || fresh) return stand('waiting', 'wait', i.mine ? 'Waiting for an answer' : `Waiting for ${i.author}`);
  return stand('issue', 'new', 'No answer yet');
}

/** How a claimed work stands. `asks` means its agent has a question. */
export function workStanding(w: Work, asks: boolean): Standing {
  if (asks) return stand('question', 'turn/ask', w.rp_waiting ? 'River Pilot needs your answer' : 'Has a question for you');
  if (w.over) return stand(w.over === 'merged' ? 'merged' : 'closed', 'over', standName(w));
  if (w.stage === 'ready' || w.stage === 'nothing') return stand('ready', 'ready', standName(w));
  if (w.stage === 'failed') return stand('failed', 'turn/trouble', standName(w));
  if (w.stage === 'stopped') return stand('waiting', 'turn/trouble', standName(w));
  if (w.stage === 'opened') return w.pr_news ? stand(w.pr_news === 'Approved' ? 'merge' : 'changes', 'open/news', w.pr_news) : stand('taken', `open/${w.pr_checks || 'none'}`, standName(w));
  return stand('agent', w.stage === 'queued' ? 'busy/queue' : 'busy/now', standName(w));
}

export const choiceTone: Record<Choice, Tone> = { approve: 'good', comment: 'wait', request_changes: 'bad', decline: 'bad' };
