/**
 * Links in the embedded terminal — the two kinds xterm knows about, and file
 * paths (D178, at the end of this file).
 *
 * - **OSC 8 hyperlinks**: the program wraps text in an escape that carries the
 *   target. Claude Code prints its links this way. xterm's *default* handler for
 *   these asks `window.confirm()` and then calls `window.open()` — and the Tauri
 *   webview drops `window.open()`, so the user confirmed and nothing happened
 *   (reported 2026-12-06). The `linkHandler` option replaces that default.
 * - **Plain URLs in the output**: xterm detects none of these by itself; that is
 *   what `@xterm/addon-web-links` is for, and without it they were not
 *   clickable at all (same report).
 *
 * Both end in the system browser through the opener plugin, the same path the
 * Settings page's update links take (`opener:default` covers http/https in
 * every window the default capability names, pop-outs included). The call
 * itself lives in views/Terminal.tsx: this module stays plain (layering.test).
 */

/** The addon's own URL pattern, plus one thing it does not know: in Chinese
 *  prose a URL is routinely followed by full-width punctuation or by the next
 *  word with no space at all: https://localhost:3000, then a full-width comma,
 *  then the rest of the sentence. The stock pattern only stops at ASCII
 *  whitespace and ASCII punctuation, so it would take the comma and the words
 *  after it into the link and open a URL that does not exist.
 *
 *  Excluded on top of the stock set: General Punctuation (U+2000–206F: “ ” —
 *  …) and everything from CJK Radicals (U+2E80) up — ideographs, kana, Hangul,
 *  CJK and full-width punctuation, full-width forms, and the surrogates emoji
 *  are made of. The cost is a URL with a raw (not percent-encoded) CJK path,
 *  which stops at its first such character; programs print those encoded. */
export const TERM_URL_REGEX =
  /(https?|HTTPS?):[/]{2}[^\s"'!*(){}|\\^<>`\u2000-\u206f\u2e80-\uffff]*[^\s"':,.!?{}|\\^~[\]`()<>\u2000-\u206f\u2e80-\uffff]/;

/** What a click may hand to the system browser: http and https only, as a
 *  normalized href — or null. OSC 8 targets are chosen by whatever printed
 *  them, and `file:`, `javascript:` or a custom scheme is not something a
 *  click in a terminal should launch. (xterm already drops non-http OSC 8
 *  links unless `allowNonHttpProtocols` is set; this is the second fence, and
 *  the only one the plain-URL path has besides its pattern.) */
export function linkTarget(uri: string): string | null {
  let url: URL;
  try {
    url = new URL(uri);
  } catch {
    return null;
  }
  return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
}

// ── File paths (D178) ─────────────────────────────────────────────────────
//
// A path in the output — `src/views/Terminal.tsx:739`, `C:\work\notes.md`,
// `README.md` — becomes a link that reveals the item in the OS file manager.
// Text alone cannot tell a path from `and/or` or `1.2.0`, so this half only
// proposes: every path-shaped run, in up to four readings. The backend says
// which readings exist (terminal_resolve_paths), and only those are
// underlined. Paths with spaces are not found — a space ends the run.

/** `\uXXXX` for a regex source, built at run time. Typed out in this file the
 *  escape would be turned into the character itself on the way in (G105). */
const u = (cp: number) => `\\u${cp.toString(16).padStart(4, "0")}`;

/** Letters a CJK file name is made of: kana, CJK ideographs (Extension A and
 *  the main block), Hangul syllables, CJK compatibility ideographs. Not CJK
 *  *punctuation*: a full-width comma or full stop ends a path the way a space
 *  does. */
const CJK_LETTERS = (
  [
    [0x3040, 0x30ff],
    [0x3400, 0x4dbf],
    [0x4e00, 0x9fff],
    [0xac00, 0xd7af],
    [0xf900, 0xfaff],
  ] as const
)
  .map(([a, b]) => `${u(a)}-${u(b)}`)
  .join("");

/** A maximal run of what a path is written with. Deliberately narrow on the
 *  ASCII side: brackets, quotes, backticks, `*` and `,` are how output wraps
 *  or lists paths — `Read(src/a.ts)`, `**a.md**`, `a.ts, b.ts` — so they end
 *  a run instead of joining it. */
const PATH_RUN = new RegExp(`[A-Za-z0-9._\\-/\\\\:~@+${CJK_LETTERS}]+`, "g");
const CJK_HEAD = new RegExp(`^[${CJK_LETTERS}]+`);
const CJK_TAIL = new RegExp(`[${CJK_LETTERS}]+$`);

/** `:12` or `:12:5` — how compilers, grep and agents point at a line. Kept in
 *  the underline, left out of what is looked up. */
const LINE_SUFFIX = /(?::\d+){1,2}$/;

/** Path-shaped: has a separator and something besides separators and dots,
 *  or is a bare `name.ext` whose extension has a letter (so `README.md` and
 *  `.gitignore`, not `1.2.0` or `...`). */
function looksLikePath(p: string): boolean {
  if (/[/\\]/.test(p)) return /[^/\\.:~]/.test(p);
  return /^[^/\\]*\.(?=[A-Za-z0-9]*[A-Za-z])[A-Za-z0-9]{1,10}$/.test(p);
}

/** One reading of a run: the line's `[start, end)` to underline and the path
 *  to look up. */
export interface PathReading {
  start: number;
  end: number;
  query: string;
}

/** Runs read per line. Sixteen paths on one line is already a listing, not
 *  prose; the backend caps what it looks at the same way (four readings each
 *  is its 64). */
export const MAX_PATH_RUNS = 16;

/**
 * Every path-shaped run in `line`, each as its readings in preference order —
 * the first one the backend says exists is the link.
 *
 * Why several readings: Chinese prose runs a path straight into the words
 * around it with no space on either side, and a file name can itself be
 * Chinese (termLinks.test.ts has both). So a run may start or end in CJK
 * letters that are or are not part of the path, and only the filesystem knows
 * which. The readings are the
 * whole run, then without its trailing CJK, without its leading CJK, and
 * without both; each with sentence punctuation peeled off its ends.
 */
export function pathCandidates(line: string): PathReading[][] {
  const out: PathReading[][] = [];
  for (const m of line.matchAll(PATH_RUN)) {
    if (out.length === MAX_PATH_RUNS) break;
    const run = m[0];
    const at = m.index;
    if (run.includes("://")) continue; // a URL; the URL link has it
    const head = CJK_HEAD.exec(run)?.[0].length ?? 0;
    const tail = CJK_TAIL.exec(run)?.[0].length ?? 0;
    const cuts: [number, number][] = [
      [0, run.length],
      [0, run.length - tail],
      [head, run.length],
      [head, run.length - tail],
    ];
    const readings: PathReading[] = [];
    for (const [from, to] of cuts) {
      if (to <= from) continue;
      const text = run.slice(from, to);
      const lead = /^:+/.exec(text)?.[0].length ?? 0;
      const shown = text.slice(lead).replace(/[.:]+$/, "");
      const query = shown.replace(LINE_SUFFIX, "");
      if (!looksLikePath(query)) continue;
      const start = at + from + lead;
      if (readings.some((r) => r.start === start && r.query === query)) continue;
      readings.push({ start, end: start + shown.length, query });
    }
    if (readings.length > 0) out.push(readings);
  }
  return out;
}
