import { app, type View } from './store.svelte';
import { checking, issueStanding, signs, stages, standing, workStanding, type Standing, type Tone } from './state';
import type { Busy, Issue, Need, Pull, QueueItem, Work } from './types';
import { look, lookIssue, stageName } from './words';

/** One line of a list. */
export interface Row {
  id: number | string;
  s: Standing;
  /** What it shows, by the kind of the list. */
  pull?: Pull; issue?: Issue; work?: Work; need?: Need; mate?: { name: string; b: Busy };
  /** An AI reads it, or it waits for one: where that is shown, and what to say. It stays in its stage meanwhile. */
  doing?: { at: 'now' | 'queue'; tone: Tone; icon: string; text: string };
  /** Somebody or something is at work on it. */
  busy?: boolean;
}
export interface Part { id: string; name: string; tone: Tone; rows: Row[] }

const nth = (n: number) => (n === 0 ? 'Next in the queue' : `Number ${n + 1} in the queue`);
/** Why something in the queue isn't being read yet. */
export function waiting(q: QueueItem, at: number, p?: Pull): string {
  if (q.hold === 'checks') return p?.checks_all ? `Waits for its checks, ${p.checks_done} of ${p.checks_all} are done` : 'Waits for its checks';
  if (q.hold === 'failed') return "Its checks failed, so it isn't reviewed by itself";
  if (q.hold === 'team') return `Waits for the review of ${q.who}`;
  return app.queue.paused ? `${nth(at)}, which stands still` : nth(at);
}
const holds: Record<string, Tone> = { failed: 'bad', checks: 'wait', team: 'wait' };
export const paused: Record<string, string> = { user: 'You have paused the queue.', restart: 'PullPatrol was closed while these were waiting.', limit: 'This month’s limit for the AI is reached.' };

/** Where everything stands. The numbers at the left and the lists come from the same place, so they never disagree. */
class Board {
  me = $derived(app.account.user ?? '');
  push = $derived(['ADMIN', 'MAINTAIN', 'WRITE'].includes(app.repo?.permission ?? ''));

  private queued(kind: 'pull' | 'issue', number: number, p?: Pull): Row['doing'] { const at = app.waits(kind, number), q = app.queue.items[at]; return q && { at: 'queue', tone: holds[q.hold] ?? 'calm', icon: 'clock', text: waiting(q, at, p) }; }
  private reading(by: string, more = ''): Row['doing'] { return { at: 'now', tone: 'calm', icon: 'eye', text: `${by ? `The AI of ${by}` : 'Your AI'} is reading it${more}` }; }
  pull(p: Pull): Row {
    const r = app.reviews[p.number], row = { id: p.number, pull: p, s: standing(p, r, this.push) };
    if (p.state !== 'open') return row;
    if (look(r, p) === 'running') { const done = r.axes.filter((a) => a.state === 'done').length; return { ...row, doing: this.reading('', done ? `, ${done} of ${r.axes.length} answers are there` : '') }; }
    const by = app.reader(p);
    return { ...row, doing: this.queued('pull', p.number, p) ?? (by ? this.reading(by) : undefined) };
  }
  issue(i: Issue): Row {
    const t = app.triages[i.number], w = app.works.find((w) => w.repo === app.name && w.issue === i.number && !w.over) ?? app.works.find((w) => w.repo === app.name && w.issue === i.number);
    const row = { id: i.number, issue: i, s: issueStanding(i, t, w, this.me, app.mates('agent', i.number)[0]?.name) };
    if (i.state !== 'open') return row;
    if (lookIssue(t) === 'running') return { ...row, doing: this.reading('') };
    const by = app.mates('issue', i.number).find((m) => m.b.stage === 'run')?.name;
    return { ...row, doing: this.queued('issue', i.number) ?? (by ? this.reading(by) : undefined) };
  }
  pulls = $derived<Row[]>(app.shown.pulls === 'open' ? (app.pulls?.items ?? []).map((p) => this.pull(p)) : []);
  issues = $derived<Row[]>(app.shown.issues === 'open' ? (app.issues?.items ?? []).map((i) => this.issue(i)) : []);
  agents = $derived<Row[]>([
    ...app.works.map((w): Row => { const s = workStanding(w, app.asks(w).length > 0 || !!w.rp_waiting); return { id: w.id, work: w, s, busy: s.part === 'now' }; }),
    ...app.teams.flatMap((t) => t.people.flatMap((p) => p.busy.filter((b) => b.kind === 'agent').map((b): Row => ({ id: `${p.name}:${b.id}`, mate: { name: p.name, b }, s: { id: 'agent', group: 'team', part: '', tone: 'calm', icon: 'person', text: `${p.name}: ${(stageName[b.stage as keyof typeof stageName] ?? 'at work').toLowerCase()}`, more: '' } })))),
  ]);
  inbox = $derived<Row[]>(app.inbox.filter((n) => n.group !== 'new').map((n): Row => ({ id: nid(n), need: n, s: { id: n.state, group: 'all', part: n.group, tone: (signs[n.state] ?? signs.new)[0], icon: (signs[n.state] ?? signs.new)[1], text: n.why, more: '' } })));
  /** What nobody has looked at is only counted, by its repository. */
  fresh = $derived.by(() => {
    const out: { repo: string; kind: 'pulls' | 'issues'; n: number }[] = [];
    for (const n of app.inbox) if (n.group === 'new') { const kind = n.kind === 'issue' ? 'issues' : 'pulls', x = out.find((o) => o.repo === n.repo && o.kind === kind); if (x) x.n++; else out.push({ repo: n.repo, kind, n: 1 }); }
    return out;
  });
  /** What the AI is doing with pull requests or issues, to say so on every page. */
  busy(view: View, short = false): string {
    if (view !== 'pulls' && view !== 'issues') return '';
    const now = this[view].filter((r) => r.doing?.at === 'now').length, next = app.queue.items.filter((q) => q.kind === (view === 'pulls' ? 'pull' : 'issue')).length;
    return [now ? (short ? `${now} now` : `${now} being ${view === 'pulls' ? 'reviewed' : 'read'}`) : '', next ? `${next} ${short ? 'queued' : 'in the queue'}` : ''].filter(Boolean).join(', ');
  }
  rows(view: View): Row[] { return this[view]; }
  /** Whether something is shown in a stage. */
  at(r: Row, stage: string) { return stage === 'now' || stage === 'queue' ? r.doing?.at === stage : r.s.group === stage; }
  /** There is one queue for everything, so it has the same number everywhere. */
  count(view: View, stage: string) { return stage === 'all' ? this[view].length : stage === 'queue' ? app.queue.items.length : this[view].reduce((n, r) => n + +this.at(r, stage), 0); }

  /** The parts of a stage that have something in them. All stages together are split by stage. */
  parts(view: View, stage: string, rows: Row[]): Part[] {
    if (stage === 'all' && view !== 'inbox') return stages[view].filter((s) => !s.across).map((s) => ({ id: s.id, name: s.name, tone: s.tone, rows: rows.filter((r) => r.s.group === s.id) })).filter((g) => g.rows.length);
    const s = stages[view].find((s) => s.id === stage) ?? stages[view][0], mine = rows.filter((r) => this.at(r, s.id));
    const out = s.parts.map(([id, name, tone]) => ({ id, name, tone, rows: mine.filter((r) => r.s.part === id) }));
    // Whatever has no part of its own stays visible.
    out.push({ id: '', name: '', tone: s.tone, rows: mine.filter((r) => !s.parts.some(([id]) => id === r.s.part)) });
    for (const g of out) {
      // Whoever has waited longest comes first.
      if (view === 'pulls' && stage === 'undelivered') g.rows.sort((a, b) => since(a.pull!).localeCompare(since(b.pull!)));
    }
    return out.filter((g) => g.rows.length);
  }
}
const since = (p: Pull) => p.my_word_at || p.opinions.find((w) => w.what === 'changes')?.at || p.updated;
export const nid = (n: Need) => `${n.repo}#${n.number}${n.work}`;
export const checksSay = (p: Pull) => { const c = checking[p.checks]; return c && p.checks === 'run' && p.checks_all ? `${p.checks_done} of ${p.checks_all} checks done` : c?.[2]; };

export const board = new Board();
