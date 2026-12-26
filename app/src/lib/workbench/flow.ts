import type { Range } from './flowFigures';
import type { OpenReason } from './reviewText';
import type {
  AiConnection, CodexStep, ExistingTranslation, JobNeed, LauncherId, LeftOut, MapInfo, MapWay, MapWayOption, PlanUse, PrepPhase, Preset, PreviousPreview, RowId, Sample,
  Scope, ScopeUnit, SharedMap, SignInCause, SpeechLevel, TermStyle, TextKind,
} from './ipc';

// What each step of a translation shows and can do. It holds facts and codes, never words or markup: a screen draws a
// `Flow`, `flow.svelte.ts` is the one the app runs on, and `flowSamples.ts` has one for every state.

/** The screens in the order a person walks them. */
export type Step = 'connect' | 'packs' | 'check' | 'start' | 'work' | 'done';

/** A code to put in words, and the raw text behind it, which stays folded. */
export type Problem = { code: string; detail: string };

export type PackFacts = {
  name: string;
  icon: string | null;
  version: string | null;
  minecraft: string | null;
  loader: string | null;
  launcher: LauncherId | null;
  path: string;
  /** A Minecraft map, not a modpack. */
  map: boolean;
  /** It came in one file: there is no game to put it into, and this many of its mods are only named there. */
  zip?: { missingMods: number } | null;
};

/** What the first screen has switches for, each starting where the settings have it. */
export type Switch = 'apply' | 'share' | 'slow';
/** Whose account the calls go to. `organization`: it gets the bill, and `account` is its name. */
export type Payer = { kind: 'free' | 'plan' | 'key' | 'organization'; provider: string; account: string | null };
export type Cost = {
  payer: Payer;
  /** What it will likely come to, in US dollars; null when nothing is billed or a price is not known. */
  usd: Range | null;
  /** The most it can come to: what pressing the button agrees to. */
  capUsd: number | null;
  /** How much of the plan's limit it takes, 0 to 1, when that is known. */
  share: Range | null;
  /** The model whose price nobody knows: neither a figure nor a cap holds. */
  unpriced: string | null;
};

// --- 0. the AI ------------------------------------------------------------------------

/** A sign-in under way or how the last one ended. The browser waits for the person, or `code` goes in at `url`. */
export type SignInView = { provider: string } & (
  | { step: 'opening' } | CodexStep
  | { step: 'failed'; cause: SignInCause | null; detail: string }
  | { step: 'cancelled' }
);
export type ConnectView = {
  /** What was found on this computer, those that work right now first; null while the app looks. */
  found: AiConnection[] | null;
  /** The provider new translations use. */
  using: string | null;
  signIn: SignInView | null;
  /** A key or a server is being tried, or an AI that was picked, and what came of it. */
  trying: { provider: string; how: 'key' | 'pick'; problem: Problem | null } | null;
};

// --- jobs, wherever they show ---------------------------------------------------------

/** Where a job stands. `queued`: its turn comes once another one is through. `finishing`: translated, and going into the
 * game or to moru.gg. */
export type JobStatus = 'queued' | 'running' | 'waiting' | 'paused' | 'needs' | 'finishing' | 'done' | 'stopped';
export type JobCard = {
  id: string;
  pack: PackFacts;
  target: string;
  status: JobStatus;
  /** Of the whole job, sharing included, 0 to 1: it only ever grows. Null before its first number. */
  progress: number | null;
  /** Lines translated, of all it translates. */
  lines: { done: number; total: number } | null;
  minutesLeft: Range | null;
  /** When it goes on by itself, Unix ms. */
  resumesAt: number | null;
  need: JobNeed | null;
  /** What it goes on after by itself. */
  waits: 'limit' | 'network' | 'retry' | null;
  /** What a finished job still waits for (game closed, folder, share name, network). */
  hold?: FollowUp['hold'];
  /** It ended while nobody looked. */
  unseen: boolean;
  applied: boolean;
  shared: boolean;
  /** For a map job, whether it made a resource pack alone or a translated copy of the map. */
  way?: MapWay | null;
  /** What it left untranslated. */
  left: number;
  changedAt: number;
};

// --- 1. what to translate -------------------------------------------------------------

/** `new`: never translated. `shared`: moru.gg has it. `updated`: translated, and the pack is another version now. `open`: a
 * job on it is not through. */
export type PackState = 'new' | 'shared' | 'updated' | 'translated' | 'open';
export type PackRow = PackFacts & {
  id: string;
  launcher: LauncherId;
  playedAt: number | null;
  state: PackState;
  /** Its translation is in the game. */
  applied: boolean;
  shared: ExistingTranslation | null;
  /** The job its state is about. */
  job: JobCard | null;
};
export type LauncherFolder = { launcher: LauncherId; path: string | null; custom: boolean; packs: number; problem: Problem | null };
export type PacksView = {
  /** The first look at the launchers is still under way. */
  loading: boolean;
  /** Jobs that run, wait or need the person, and those that ended while nobody looked. */
  pinned: JobCard[];
  /** The last played first. */
  packs: PackRow[];
  launchers: LauncherFolder[];
  /** The pack that is being opened. */
  opening: string | null;
  problem: Problem | null;
};

// --- 2. looking at it -----------------------------------------------------------------

export type CheckView = { pack: PackFacts; source: string; target: string } & Looked;
/** What came of looking at a pack. */
export type Looked =
  /** `total`: unknown until the folder was walked. `found`: files with text, by what it is for. */
  | { state: 'checking'; done: number; total: number | null; found: Partial<Record<TextKind, number>> }
  /** The pack is in the language it would be translated into, or says none: the person picks the two. */
  | { state: 'languages' }
  /** moru.gg has a translation of this pack. `lines`: what translating it anew would send. */
  | { state: 'shared'; shared: ExistingTranslation; lines: number; taking: 'downloading' | 'applying' | null; problem: Problem | null }
  /** moru.gg has a translation that fits this map, whole or in part. */
  | { state: 'shared_map'; shared: SharedMap; taking: boolean; problem: Problem | null }
  /** Nothing to translate: a job did all of it, the pack came translated, or it holds no text. `fresh`: what the pack got since
   * that job, at its price. `taken`: the job only took a translation from moru.gg. */
  | { state: 'nothing'; why: 'translated' | 'existing' | 'empty'; lines: number; files: number; job: JobCard | null;
      fresh: { lines: number; cost: Cost } | null; taken: boolean; problem: Problem | null }
  | { state: 'failed'; problem: Problem };

// --- 3. start -------------------------------------------------------------------------

export type Offer = {
  preset: Preset;
  minutes: Range | null;
  cost: Cost;
  /** `provider/model` by what it does. */
  models: { translate: string; terms: string; review: string; merge: string; pictures?: string };
  /** In the provider's batches: about half the price, hours instead of minutes. Null where there are none. */
  slow: { minutes: Range | null; cost: Cost } | null;
  /** None of its models sees: pictures stay as they are. */
  blind?: boolean;
  /** A stronger picture reader on the same account; null when already using the strongest. */
  betterReader?: string | null;
};
export type StartView = {
  pack: PackFacts;
  source: string;
  target: string;
  /** Lines it would send, and lines it keeps: from an earlier job, moru.gg or an older version's folder. */
  lines: number;
  kept: number;
  keptFrom: PreviousPreview['sources'];
  /** Of `lines`, those the translation memory has. */
  remembered: number;
  /** Lines that are in the language already. */
  existing: number;
  kinds: { kind: TextKind; files: number; lines: number }[];
  /** Files that cannot be read or written, by path. */
  unreadable: string[];
  map: MapInfo | null;
  /** Available translation ways for a map (resource pack only vs. translated map copy); empty for a modpack. */
  ways?: MapWayOption[];
  /** Picking or removing a separate resource pack for this map and rescanning it. */
  mapPackBusy?: boolean;
  /** Pictures that may have words (wall pictures on a map, menu/guide pictures in a modpack). */
  pictures?: number;
  /** The pack by mod and kind, and what is left out of it (`scope.ts` edits it). */
  units: ScopeUnit[];
  scope: Scope;
  leftOut: LeftOut & { mods: number };
  /** Null while the AI's models are looked up; empty without an AI. */
  offers: Offer[] | null;
  chosen: Preset;
  slow: boolean;
  /** Into the game; a map always gets its translated copy. Null where there is no game: a pack that came in one file. */
  apply: boolean | null;
  /** To moru.gg. Null where that cannot be: the example, a pack without its mods, or a site that is not set. */
  share: boolean | null;
  speech: SpeechLevel;
  terms: TermStyle;
  /** Why the button does nothing now. `limit_unpriced`: the person set a limit, and nobody knows this model's price. */
  blocked: 'no_ai' | 'nothing' | 'counting' | 'starting' | 'limit_unpriced' | null;
  /** The person's own limit for a translation, in US dollars. */
  limitUsd: number | null;
  /** The job that goes first. */
  behind: JobCard | null;
  problem: Problem | null;
};

// --- 4. working -----------------------------------------------------------------------

/** The parts of a job, in order. `place`: into the game, or a map's copy. `share`: to moru.gg. */
export type StageId = 'pictures' | 'brief' | 'terms' | 'translate' | 'review' | 'redo' | 'place' | 'share';
export type StageView = {
  id: StageId;
  state: 'todo' | 'doing' | 'done';
  /** Lines, or scenes for the review; `total` 0 before it is known. */
  done: number;
  total: number;
  /** Pictures in this stage that could not be read. */
  unread?: number;
};
export type LiveLine =
  | { kind: 'line'; id: number; file: string; key: string; source: string; text: string }
  /** What a reviewer or a check changed. `before` null: it had no translation. `reason`: in the target language. */
  | { kind: 'fix'; id: number; file: string; key: string; source: string; before: string | null; text: string;
      category: FixCategory; reason: string | null };
export type FixCategory = 'format' | 'terminology' | 'style' | 'translation';
/** A name and its one translation; `target` null while the agents still talk about it. `rows`: where it stands, 0 when that was not
 * counted. */
export type LiveTerm = {
  source: string; target: string | null; rows: number;
  /** What it was called until now, and why it is what it is, in the target language. */
  before?: string | null; why?: string | null;
};
/** A line that is being read or translated now. */
export type ReadingSample = { stage: StageId; file: string; key: string; source: string };
export type Crew = { pictures?: number; terms: number; translate: number; review: number; redo: number };
/** What only the person can put right, and the one thing that does. */
export type NeedView = {
  what: JobNeed;
  fix: 'see_price' | 'sign_in' | 'top_up' | 'choose_ai' | 'find_folder' | 'find_pack' | 'check_again' | 'resume' | 'other_pack';
  problem: Problem | null;
};
/** An AI that can go on with the job from here, and what is left at its price. */
export type OtherAi = { ai: AiConnection; cost: Cost; minutes: Range | null };
export type WorkView = {
  job: JobCard;
  /** Nothing is sent yet: the run gets ready. */
  starting: boolean;
  /** The person's word is on its way. */
  stopping: 'pause' | 'cancel' | null;
  stages: StageView[];
  /** The stage the run is at. */
  at: StageId | null;
  /** Requests out now, by what they do, and the most there may be. */
  crew: Crew;
  atOnce: number;
  /** A provider's limit slows it down until then. */
  slowed: { until: number | null; atOnce: number } | null;
  linesPerMinute: number | null;
  /** Files being worked on (`laneName` names them). */
  files: { path: string; done: number; total: number }[];
  /** The newest first. */
  live: LiveLine[];
  fixes: number;
  /** What was made out about the pack and who speaks in it, in the target language; null until then. */
  brief: { about: string; voices: { who: string; how: string }[] } | null;
  /** Names with one translation everywhere, the last settled first (the newest of them, `decided` counts all), and those
   * that are still talked about. */
  terms: LiveTerm[];
  decided: number;
  /** What the requests that are out now are about. */
  reading: ReadingSample[];
  phase: PrepPhase | null;
  /** The translation is done and goes to where it is used. `files`: what was written there, the newest first. */
  finishing: { place: FollowUp; share: FollowUp & { url: string | null }; copy: DoneView['copy']; files: string[] } | null;
  cost: Cost & { spentUsd: number };
  /** The model that took over, by what it does. */
  switched: Partial<Record<'translate' | 'terms' | 'review', string>>;
  /** What it waits for. `sure`: the provider named the time. */
  waiting: { why: 'limit' | 'network' | 'retry'; at: number; sure: boolean; problem: Problem | null } | null;
  /** A limit stopped it, and it was told not to go on by itself. */
  pausedBy: 'limit' | null;
  goesOn: boolean;
  need: NeedView | null;
  /** What is left and what it comes to, where that has to show before the job goes on. */
  rest: { lines: number; cost: Cost } | null;
  /** The ones that cost nothing more first. */
  others: OtherAi[];
  /** The sign-in to its AI that is under way, or how that ended. */
  signIn: SignInView | null;
  problem: Problem | null;
};

// --- 5. done --------------------------------------------------------------------------

/** How one of the things that follow a translation stands. `off`: not asked for, or taken back. */
export type FollowUp = {
  state: 'off' | 'waiting' | 'doing' | 'done' | 'failed';
  /** What it waits for. `game_unsure`: only the person can say that the game is closed. `name`: it has none to be shared by. */
  hold: 'game' | 'game_unsure' | 'folder' | 'network' | 'site' | 'name' | null;
  /** When it is tried again by itself. */
  at: number | null;
  problem: Problem | null;
};
export type DoneView = {
  job: JobCard;
  /** Into the game, or a map's copy. */
  place: FollowUp;
  /** It was in the game, and the person took it out. */
  takenOut: boolean;
  share: FollowUp & { url: string | null; anonymous: boolean };
  /** What was put into the game: null for a map or before it is there. `worlds`: how many got the datapack. */
  applied: { language: string | null; resourcePack: string | null; manualDatapack: boolean } | null;
  /** The page on moru.gg it came from, when nobody here made it. */
  takenFrom: string | null;
  /** A map's copy or resource pack: the folder that opens. */
  copy: { directory: string; path: string; zip: boolean; way?: MapWay } | null;
  /** Pictures with their words translated (map copy or modpack files). */
  pictures?: number;
  /** One translated picture shown on the done screen. */
  picture?: import('./ipc').MapPicture | null;
  /** Pictures that stay as they are because no model could read them, and what reading them now costs. `sees` false: the
   * AI in use can't see, another one has to. */
  picturesUnread?: { count: number; sees: boolean; cost: Cost | null; problem: Problem | null } | null;
  /** Resource-pack-only coverage for a map whose text lives behind language keys. */
  packOnly?: { covered: number; total: number; full: boolean } | null;
  /** After a pack-only map job, switching to a modified map copy translates only the remaining lines. */
  expandMap?: { lines: number; stays: Record<string, number>; cost: Cost | null; problem: Problem | null } | null;
  /** What came of a modpack ZIP, for the person to put into the pack themselves, and where each goes. Empty where moru does it. */
  files: { name: string; to: 'resourcepacks' | 'pack' }[];
  /** Lines changed since it went where it is used: what still has the old ones. */
  behind: { place: boolean; share: boolean };
  quality: {
    lines: number;
    /** Lines a reviewer read, and lines changed after they were first translated. */
    reviewed: number;
    corrected: number;
    /** Names and terms that are the same everywhere. */
    terms: number | null;
    /** Lines that stay in the source language. */
    left: number;
  } | null;
  /** What stays in the source language, by file, and why. `first`: the row review opens at. */
  left: { file: string; lines: number; reason: string; kind: OpenReason; first: RowId }[];
  /** A few finished lines worth showing. */
  samples: Sample[];
  planUse: PlanUse[];
  /** From before moru kept what its reviewers did: nobody read any of it. */
  older: boolean;
  /** Lines no reviewer read. */
  unread: number;
  /** Having them read: just those (`rest`), or every line once more. `cost` null: not worked out yet, or `problem` says why it
   * cannot be. */
  review: { rest: boolean; cost: Cost | null; problem: Problem | null } | null;
  /** Translating what is left again. `cost` null: it could not be told, and `problem` says why. */
  retry: { cost: Cost | null; running: { done: number; total: number | null } | null; fixed: number | null; problem: Problem | null };
  /** `start`: the launcher starts this very pack. `open`: it only opens. */
  play: 'start' | 'open' | null;
  spentUsd: number;
  payer: Payer;
  problem: Problem | null;
};

// --- telling it in words --------------------------------------------------------------

/** What a chat message that asked for a translation came to. */
export type ChatRun =
  | { state: 'running' | 'ended'; job: JobCard }
  /** It costs more than a message may spend unseen: the button starts it. */
  | { state: 'price'; pack: PackFacts; lines: number; preset: Preset; minutes: Range | null; cost: Cost }
  | { state: 'refused'; why: 'one_per_message' | 'other_pack' | 'running'; job: JobCard | null }
  | { state: 'cancelled' };
/** What a card in the chat is about. `refused`: the message had started that job already. */
export type ChatRunOf = { job: string } | { price: true } | { refused: string };

// --- all of it ------------------------------------------------------------------------

export interface Flow {
  readonly step: Step;
  /** The app keeps working with its window closed. Without it the window has to stay open. */
  readonly runsWithoutWindow: boolean;
  /** A folder or a file can be dropped on the window. */
  readonly takesDrops: boolean;
  /** Something is held over the window, or what was let go is being opened. */
  readonly dropping: 'over' | 'opening' | null;
  /** Goes up when something was opened from outside the screens: what lies over them gives way. */
  readonly calls: number;
  readonly connect: ConnectView;
  readonly packs: PacksView;
  readonly check: CheckView | null;
  readonly start: StartView | null;
  readonly work: WorkView | null;
  readonly done: DoneView | null;
  /** Every job, the newest first. */
  readonly past: JobCard[];
  /** What a card in the chat shows now: its job, or the price of the pack that is open. */
  chatRun(of: ChatRunOf): ChatRun | null;

  /** Back to the packs, or to the choice of an AI. Whatever runs goes on. */
  go(step: 'packs' | 'connect'): void;
  /** Work, or what came of it. */
  openJob(id: string): void;

  /** Look again for what is signed in, saved or running on this computer. */
  findAi(): Promise<void>;
  /** Translate with it from now on. */
  useAi(provider: string): Promise<void>;
  signIn(provider: string, how?: 'browser' | 'code'): Promise<void>;
  /** Stop signing in, or let go of what did not work. */
  cancelSignIn(): void;
  /** Where a code goes in, or where Claude Code comes from, in the browser. */
  openPage(page: 'code' | 'claude'): Promise<void>;
  /** `url`: an OpenAI-compatible server's address. */
  saveKey(provider: string, key: string, url?: string): Promise<void>;
  /** Choose one another time. */
  later(): void;

  /** Open a pack: where it leads is the app's to find out. */
  pickPack(id: string): Promise<void>;
  pickFolder(): Promise<void>;
  /** A map's world folder, or the zip it is shared as. */
  pickMap(zip: boolean): Promise<void>;
  findPacks(): Promise<void>;
  setLauncherFolder(launcher: LauncherId, reset: boolean): Promise<void>;

  cancelCheck(): void;
  checkAgain(): Promise<void>;
  /** The translation moru.gg has: downloaded, checked and put into the game. */
  takeShared(): Promise<void>;
  /** Keep the lines of a map that moru.gg has, and translate the others. */
  translateRest(): Promise<void>;
  translateAnyway(): void;
  /** What a pack got since its finished job, at the price that shows. */
  translateFresh(): Promise<void>;

  setLanguages(source: string, target: string): void;
  choose(preset: Preset): void;
  setSlow(on: boolean): void;
  setApply(on: boolean): void;
  setShare(on: boolean): void;
  setScope(scope: Scope): Promise<void>;
  /** Choose a separate resource pack (ZIP or folder) for the open map and re-scan it. */
  chooseMapPack?(zip: boolean): Promise<void>;
  /** Take off the separately chosen resource pack for the open map and re-scan it. */
  clearMapPack?(): Promise<void>;
  /** Set the model that reads pictures (`''` follows the chosen preset). */
  setPicturesModel?(model: string): Promise<void>;
  /** For this and later translations. */
  setTone(speech: SpeechLevel, terms: TermStyle): Promise<void>;
  /** The one click: translate, review, put into the game and share, up to the cap that shows. */
  begin(): Promise<void>;

  pause(): Promise<void>;
  /** Also one that was given up. */
  resume(): Promise<void>;
  /** Give it up; what was translated stays. */
  cancel(): Promise<void>;
  setGoesOn(on: boolean): Promise<void>;
  setAtOnce(requests: number): Promise<void>;
  /** The need's one action. */
  fix(): Promise<void>;
  /** Go on with one of the others, at the price that shows with it. */
  resumeWith(provider: string): Promise<void>;

  /** Put into the game, or share, now. `gameClosed`: the person's own word. */
  place(gameClosed?: boolean): Promise<void>;
  takeOut(): Promise<void>;
  share(): Promise<void>;
  /** Share it under this name. */
  name(name: string): Promise<void>;
  /** Start the pack in its launcher, or open the launcher. */
  play(): Promise<void>;
  openSite(): Promise<void>;
  openFolder(): Promise<void>;
  /** Whether it was saved. */
  saveZip(): Promise<boolean>;
  /** Save only the resource pack covering a map's language-key rows; returns whether it was saved. */
  savePack?(): Promise<boolean>;
  /** Switch a finished pack-only map job to a full map copy, keeping translated lines and translating only the rest. */
  expandToCopy?(): Promise<void>;
  /** Have the pictures read that no model could, and what is in them translated. */
  readPictures?(): Promise<void>;
  /** Say where the pack of a job went. */
  findFolder(): Promise<void>;
  /** Put the corrected lines where the translation is used: the game or a map's copy, and moru.gg. */
  sendFixes(): Promise<void>;
  /** Translate again what stayed in the source language. */
  retryLeft(): Promise<void>;
  /** Have the lines nobody read reviewed, or all of an older one. */
  reviewAll(): Promise<void>;
  /** Forget a job and its files. What it put into the game stays. */
  deleteJob(id: string): Promise<void>;
}

const presets: readonly Preset[] = ['quick', 'balanced', 'best'];
/** The person's usual preset, or the nearest one below it: presets that come to the same are offered once. */
export function usualPreset(offered: readonly Preset[], wanted: Preset): Preset | null {
  return presets.slice(0, presets.indexOf(wanted) + 1).findLast(preset => offered.includes(preset)) ?? offered[0] ?? null;
}

// --- how far a job is -----------------------------------------------------------------

/** What each part takes of a job's time, about: the bar moves with the clock, not with the count of parts.
 * When a run reads pictures, its share comes out of `translate`. */
const weight: Record<StageId, number> = { pictures: 4, brief: 3, terms: 7, translate: 52, review: 30, redo: 5, place: 2, share: 1 };

/** How far along the whole job is, 0 to 1. Every number in it was counted. */
export function progressOf(stages: readonly StageView[]): number {
  const hasPictures = stages.some(stage => stage.id === 'pictures');
  let all = 0;
  let sum = 0;
  for (const { id, state, done, total } of stages) {
    const share = id === 'translate' && hasPictures ? weight.translate - weight.pictures : weight[id];
    all += share;
    if (state === 'done') sum += share;
    else if (total > 0) sum += share * Math.min(1, done / total);
  }
  return all ? sum / all : 0;
}
