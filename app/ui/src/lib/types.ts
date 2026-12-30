export type Grade = 'pass' | 'concerns' | 'fail';
export type State = 'waiting' | 'running' | 'done' | 'failed' | 'stopped';
export type Choice = 'approve' | 'request_changes' | 'comment' | 'decline';
export type Weight = 'note' | 'warning' | 'blocker';
export interface Label { name: string; color: string }
export interface Repo { name: string; about: string; private: boolean; branch: string; permission: string; viewer: string; merges: string[]; labels: Label[] }
export interface Pull { number: number; title: string; url: string; state: string; draft: boolean; author: string; avatar: string; newcomer: boolean; mine: boolean; branch: string; base: string; head: string; decision: string; conflicts: boolean; checks: string; checks_done: number; checks_all: number; closes: number[]; added: number; removed: number; files: number; comments: number; labels: Label[]; created: string; updated: string; fork: boolean; asked: boolean; reviewed: string; my_word: string; my_word_at: string; opinions: Word[]; recent: Commit[]; last_by: string; last_at: string }
/** Somebody's decision about a pull request, and the commit it was about. */
export interface Word { by: string; what: string; at: string; head: string }
export interface Commit { sha: string; at: string; title: string; by: string }
export interface Issue { number: number; title: string; url: string; state: string; author: string; avatar: string; mine: boolean; labels: Label[]; assignees: string[]; comments: number; votes: number; pulls: number[]; created: string; updated: string; last_by: string; last_role: string }
export interface Page<T> { items: T[]; next: string | null; total: number }
export interface Said { author: string; avatar: string; role: string; kind: string; html: string; text: string; at: string; url: string; path: string; line: number }
export interface Check { name: string; state: string; url: string }
export interface PullPage { pull: Pull; html: string; text: string; said: Said[]; checks: Check[]; closes: { number: number; title: string; text: string }[]; commits: number; log: Commit[] }
export interface IssuePage { issue: Issue; html: string; text: string; said: Said[] }
export interface Wire { level: 'info' | 'caution' | 'danger'; title: string; explain: string; path: string; line: number }
export interface Line { kind: string; old: number; new: number; text: string }
export interface DiffFile { path: string; from: string; kind: string; added: number; removed: number; binary: boolean; mode: string; hunks: { around: string; lines: Line[] }[] }
export interface Axis { id: string; state: State; grade: Grade | null; headline: string; checked: string[]; step: string; steps: number; error: string }
export interface Finding { id: string; axis: string; weight: Weight; title: string; explain: string; path: string; line: number; end: number; fix: string; replace: string | null; status: string; why: string }
/** A problem from the review before, and what became of it. */
export interface Earlier { id: string; axis: string; weight: Weight; title: string; explain: string; path: string; line: number; now: string; why: string }
export interface Since { head: string; at: number; files: string[]; gone: string[]; lost: boolean }
export interface Brief { summary: string; adds: string[]; changes: string[]; removes: string[]; impact: string; try_it: string[]; mismatch: string }
export interface Sent { what: string; at: number; url: string }
export interface Usage { input: number; cached: number; output: number; cost: number }
export interface Review { id: string; repo: string; number: number; work: string; title: string; base: string; head: string; started: number; finished: number; model: string; state: State; step: string; error: string; axes: Axis[]; findings: Finding[]; since: Since | null; earlier: Earlier[]; wires: Wire[]; rules: { path: string; about: string }[]; brief: Brief | null; verdict: { choice: Choice; why: string; held: string } | null; draft: string; unread: string[]; files: number; usage: Usage; sent: Sent[]; /** The teammate it comes from, or nothing. */ by: string; /** Built on an earlier one: only what was new has been read. */ again: boolean; /** Nothing was new, so the earlier one still holds. */ kept: boolean; rp_thread: string; rp_request: string }
export interface Triage { id: string; repo: string; number: number; title: string; seen: string; started: number; finished: number; model: string; state: State; step: string; error: string; answers: { id: string; grade: Grade | null; why: string }[]; kind: string; summary: string; severity: string; effort: string; places: { path: string; line: number; why: string }[]; plan: string[]; missing: string[]; labels: string[]; twins: { number: number; title: string; why: string }[]; next: string; why: string; draft: string; usage: Usage; sent: Sent[] }
export type Stage = 'queued' | 'preparing' | 'working' | 'checking' | 'ready' | 'nothing' | 'failed' | 'stopped' | 'opened';
export interface Work { id: string; repo: string; issue: number; title: string; url: string; feature: boolean; stage: Stage; error: string; notes: string[]; dir: string; branch: string; base: string; from: string; head: string; session: string; rp_thread: string; rp_request: string; rp_waiting: string; model: string; report: string; ran: { about: string; command: string; ok: boolean; exit: number | null }[]; added: number; removed: number; files: string[]; review: string; rounds: number; pr_title: string; pr_body: string; pr_number: number; pr_url: string; over: string; head_repo: string; pushed: string; pr_news: string; pr_checks: string; more_title: string; more: string; cost: number; created: number; updated: number }
export interface Ask { id: string; call: string; kind: string; title: string; detail: string; reason: string; view: any; always: string; trust: boolean; sites?: boolean }
export interface Call { id: string; name: string; args: string }
export interface Entry { type: string; id: string; ts: number; text?: string; auto?: boolean; calls?: Call[]; call_id?: string; name?: string; ok?: boolean; output?: string; view?: any }
export interface Choices { review_model: string; work_model: string; reviews: number; agents: number; self_review: boolean; send_back: boolean; assign: boolean; tell_issue: boolean; signature: boolean; pictures: boolean; language: string; limit: number; watch: number; notify: boolean; updates: boolean; update_minutes: number; space: number; drop_branch: boolean; wait_checks: boolean; use_river_pilot: boolean }
/** What is set for one repository. */
export interface Own { instructions: string; auto: boolean; since: number }
/** Something on a line that waits to be sent. `old` lines are ones the change removes. */
export interface Remark { path: string; line: number; end: number; old: boolean; text: string; replace?: string | null }
export interface Need { group: string; kind: 'pull' | 'issue' | 'work'; repo: string; number: number; work: string; title: string; why: string; state: string; bad: boolean; draft: boolean; checks: string; ai: Choice | null; who: string; avatar: string; at: number; note: string; text: string }
/** How a review shall be done. */
export interface Wish { text?: string; whole?: boolean; own?: boolean; now?: boolean }
export interface QueueItem { id: string; kind: 'pull' | 'issue'; repo: string; number: number; title: string; wish: Required<Wish>; checks: boolean; at: number; hold: '' | 'checks' | 'failed' | 'team'; who: string }
export interface Queue { items: QueueItem[]; paused: '' | 'user' | 'restart' | 'limit' }
/** Something a teammate is doing. */
export interface Busy { id: string; kind: 'review' | 'issue' | 'agent'; repo: string; number: number; title: string; head: string; stage: string; since: number; pull: number; files: string[] }
export interface Handed { id: string; from: string; to: string; kind: 'pull' | 'issue'; repo: string; number: number; title: string; text: string; at: number }
export interface Team { room: string; me: string; repos: string[]; people: { name: string; device: string; at: number; busy: Busy[] }[]; notes: Handed[]; trouble: string; at: number }
/** Another pull request that gets in the way of one. */
/** A pull request with checks that haven't run. */
export interface Idle { number: number; title: string; author: string; head: string; held: string[]; ci: string[]; unseen: boolean; conflicts: boolean }
export interface Clash { number: number; title: string; who: string; mine: boolean; draft: boolean; issue: number; files: string[]; same: number }
export interface Turn { id: string; ask: string; answer: string; state: State; step: string; error: string; at: number; head: string; cost: number }
export interface Talk { repo: string; number: number; turns: Turn[] }
export interface Settings { ready: boolean; model: string; effort: string; theme: string; text_size: number; choices: Choices; own: Record<string, Own>; allowed: Record<string, string[]>; ghost: { id: string; name: string }[] }
export interface Service { id: string; name: string; about: string; url: string; api: 'chat' | 'responses' | 'messages'; keys: string; keyless: boolean; connected: boolean; own: boolean }
export interface Model { id: string; name: string; context: number; vision: boolean; efforts: string[]; price_in: number; price_out: number; priced: boolean; featured: boolean; /** The maker's list price per 1M tokens, on a market such as Pro. */ list_in?: number; list_out?: number }
/** One plan as the in-app plans sheet shows it. */
export interface Plan { key: string; name: string; price_usd: number; popular: boolean; tagline: string; allowance_usd: number; max_parallel: number; max_repos: number | null; devices: number }
/** The plans of this app's product, from Starter to Max X2. */
export interface PlanList { product: string; pro_name: string; currency: string; interval: string; tiers: Plan[]; total_models: number | null; no_refund: string }
/** What one reply cost on a Pro plan, and what is left this month. */
export interface ProUse { cost_usd: number; used_period_usd: number; used_week_usd: number; used_5h_usd: number; remaining_usd: number }
export interface ProLimits { five_hour_usd: number; week_usd: number; month_usd: number; max_parallel: number; max_repos: number | null; devices: number }
/** The Pro plan as the gateway reports it. */
export interface ProMe { product: string; tier_key: string; tier_name: string; status: string; commercial_licence: boolean; allowance_usd: number; used_period_usd: number; used_week_usd: number; used_5h_usd: number; limits: ProLimits; period_start: string; period_end: string; cancel_at_period_end: boolean; remaining_usd: number; portal_url: string; upgrade_url: string }
/** The Pro account on the gateway: the person signed in with Google or GitHub. */
export interface AccountUser { id: string; email: string; name: string; picture: string; providers: { google: boolean; github: boolean } }
/** One computer linked to a Pro plan. */
export interface AccountDevice { id: string; name: string; created_at: string; last_seen_at: string }
/** A plan on the account: the same fields as ProMe, plus its computers. */
export interface AccountSubscription extends ProMe { subscription_id: string; usable: boolean; devices: AccountDevice[] }
/** The signed-in account and its plans. `device_error` says why this computer could not join the plan. */
export interface AccountView { user: AccountUser; subscriptions: AccountSubscription[]; device_error: string }
/** Where "Continue with Google / GitHub" starts: open `url` in the browser, then poll the sign-in with `code`. */
export interface AuthStart { code: string; url: string; interval: number; expires_in: number }
/** One poll of the sign-in. */
export type AccountPoll = { state: 'pending' } | { state: 'signed_in'; view: AccountView } | { state: 'failed'; message: string }
export interface Account { gh: boolean; git: boolean; user: string | null; trouble: string | null }
/** A picture or a video to look at. `before` is the same file in its old version. */
export interface Shot { src: string; video: boolean; name: string; before?: string; url?: string; blob?: { sha: string; path: string } }
