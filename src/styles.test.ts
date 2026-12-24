import { describe, expect, it } from "vitest";

// Not `./styles.css?raw` — vitest stubs .css imports to "" whatever the query.
// The virtual module is defined in vitest.config.ts; see the note there.
import css from "virtual:styles-source";
// Same `?raw` route boot.test.ts uses to hold index.html's re-stated tokens to
// the sheet — see the note there for why it is not node:fs.
import terminalSource from "./views/Terminal.tsx?raw";

/**
 * Token references in `src/styles.css` must resolve.
 *
 * A `var(--typo)` in a `color` declaration does not fall back to anything
 * sensible: the property becomes invalid-at-computed-value-time and inherits,
 * so the text renders at *full* strength instead of the intended grey. Nothing
 * warns — not the browser, not `tsc`, not the build. The 2026-08-01 UI review
 * found two such rules on the specs page (`var(--muted)`, never declared) that
 * had been silently flattening a type hierarchy for as long as they existed.
 *
 * The whole class is mechanically checkable, so it is checked here rather than
 * left to the next reader's eye.
 */

/** Custom properties declared anywhere in the sheet (`:root`, themes, media). */
function declared(sheet: string): Set<string> {
  return new Set([...sheet.matchAll(/^\s*(--[a-z0-9-]+)\s*:/gm)].map((m) => m[1]));
}

/** Custom properties read anywhere in the sheet.
 *
 *  Deliberately blind to `var(--x, fallback)`: a fallback changes what renders
 *  when `--x` is missing, not whether the reference is a typo. Rules that use
 *  one (mostly per-element variables like `--i`, `--k`) are covered by the
 *  same rule as the rest. */
function referenced(sheet: string): string[] {
  return [...sheet.matchAll(/var\(\s*(--[a-z0-9-]+)/g)].map((m) => m[1]);
}

/** The body of one rule, selected by an exact selector (`.term-pane` does not
 *  match `.term-pane-host` or `.term-pane .xterm` — the brace has to follow). */
function ruleBody(sheet: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const m = new RegExp(`${escaped}\\s*\\{([^}]*)\\}`).exec(sheet);
  return m ? m[1] : "";
}

describe("styles.css token references", () => {
  it("every var(--x) has a declaration in the sheet", () => {
    const defined = declared(css);
    const missing = [...new Set(referenced(css))].filter((name) => !defined.has(name)).sort();
    expect(missing).toEqual([]);
  });

  // The guard above is only meaningful while the sheet actually declares
  // tokens — a regex that silently stops matching would let everything pass.
  it("finds the token block", () => {
    const defined = declared(css);
    expect(defined.has("--text-1")).toBe(true);
    expect(defined.has("--text-3")).toBe(true);
    expect(defined.size).toBeGreaterThan(20);
    expect(referenced(css).length).toBeGreaterThan(100);
  });
});

/**
 * `text-overflow: ellipsis` must not sit on a flex or grid container.
 *
 * It applies to a block container's *inline* content. Put it on a flex
 * container and the children are flex items, not inline content, so it does
 * nothing at all — no error, no warning, and the rule reads as if truncation is
 * handled. `.wf-pill` carried one from the day it was written; what actually
 * happened when the workflow strip ran out of room was that phase names were
 * cut mid-glyph, so step 3 of a six-phase template read "3 S" (reported
 * 2026-08-12 while testing the interface scale).
 *
 * The same shape as the token guard above: a declaration that silently does
 * nothing, invisible to the browser, tsc and the build alike — so it is checked
 * rather than left to be spotted.
 */
describe("styles.css truncation", () => {
  /** Every `selector { body }` in the sheet, comments stripped so a commented
   *  example cannot be mistaken for a live declaration. */
  function rules(sheet: string): { selector: string; body: string }[] {
    const clean = sheet.replace(/\/\*[\s\S]*?\*\//g, "");
    return [...clean.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({
      selector: m[1].trim().split("\n").pop()!.trim(),
      body: m[2],
    }));
  }

  it("finds rules to check", () => {
    // The guard is only meaningful while the parse still works.
    const all = rules(css);
    expect(all.length).toBeGreaterThan(200);
    expect(all.some((r) => /text-overflow:\s*ellipsis/.test(r.body))).toBe(true);
  });

  it("no rule declares text-overflow on a flex or grid container", () => {
    const dead = rules(css)
      .filter(
        (r) =>
          /text-overflow:\s*ellipsis/.test(r.body) &&
          /display:\s*(inline-)?(flex|grid)/.test(r.body),
      )
      .map((r) => r.selector);
    expect(dead, "text-overflow is inert on a flex/grid container").toEqual([]);
  });
});

/**
 * The element handed to `term.open()` must carry no padding of its own.
 *
 * FitAddon sizes the terminal from `getComputedStyle(parentElement).height`,
 * and under `box-sizing: border-box` that is the *border box* — padding
 * included. It then subtracts the padding of the terminal element itself and
 * never the parent's, so every pixel of padding on `.term-pane` was counted as
 * room for rows. 16px of it bought one row too many, which `.term-pane-host`'s
 * `overflow: hidden` sliced through the middle (reported 2026-08-05, G060).
 *
 * What let it survive is that it only *showed* intermittently: the surplus
 * lands somewhere in (0, one row] depending on the window height, and only the
 * part beyond the host's own slack is visible, so about half of all heights hid
 * it completely. Nothing about the rule looks wrong when read, which is exactly
 * why it is checked mechanically instead.
 */
describe("terminal pane geometry", () => {
  it("finds the rule", () => {
    expect(ruleBody(css, ".term-pane")).toMatch(/position:\s*absolute/);
    expect(ruleBody(css, ".term-pane-host")).toMatch(/overflow:\s*hidden/);
  });

  it("insets the terminal with `inset`, never `padding`", () => {
    const body = ruleBody(css, ".term-pane");
    expect(body).not.toMatch(/(?:^|;)\s*padding(?:-[a-z]+)?\s*:/);
    expect(body).toMatch(/(?:^|;)\s*inset\s*:/);
  });

  /* A whole number of rows rarely fills the pane exactly, and xterm.css paints
   * `.xterm-viewport` — which spans the whole box — a hardcoded #000 that
   * xterm 6 never themes. Without an override the remainder shows as a band in
   * the wrong colour (G060). */
  it("repaints .xterm-viewport, which xterm hardcodes to #000", () => {
    expect(ruleBody(css, ".term-pane .xterm-viewport")).toMatch(
      /background-color:\s*var\(--term-bg\)/,
    );
  });

  /* Chromium's default CJK punctuation trimming makes xterm's measured glyph
   * width disagree with the drawn one, and every full-width bracket or quote
   * then shifts the rest of its row right — selection lands beside the text and
   * line ends are pushed out of the pane (2026-12-06; the rule's comment has
   * the measurements). Nothing on screen points at a CSS property, which is
   * why this is held mechanically. */
  it("turns off CJK punctuation trimming inside the terminal", () => {
    expect(ruleBody(css, ".term-pane .xterm")).toMatch(/text-spacing-trim:\s*space-all/);
  });

  /* TERM_THEME is xterm's own options object and cannot read CSS, so the
   * surface colours exist twice. Nothing renders wrong if they drift — the two
   * halves of the same dark surface just stop matching, which reads as a
   * rendering artefact rather than as a stale constant. */
  it("TERM_THEME agrees with the CSS tokens", () => {
    const token = (name: string) =>
      new RegExp(`${name}:\\s*(#[0-9a-f]{3,8})`).exec(css)?.[1];
    const themeValue = (key: string) =>
      new RegExp(`${key}:\\s*"(#[0-9a-f]{3,8})"`).exec(terminalSource)?.[1];
    expect(themeValue("background")).toBe(token("--term-bg"));
    expect(themeValue("foreground")).toBe(token("--term-fg"));
    // Both regexes matching nothing would compare undefined to undefined.
    expect(token("--term-bg")).toMatch(/^#/);
    expect(themeValue("foreground")).toMatch(/^#/);
  });
});

/**
 * The hub's ring plane is 660 px square around a 250 px-tall hub, so it
 * reaches about 200 px above and below its own box. Being positioned, it
 * paints over everything earlier in the page that is not: on the overview
 * that was all four header buttons, on the Agents page the empty state's two
 * buttons. Nothing looked wrong; the clicks just landed on the rings
 * (2026-11-17, found by hand in `pnpm tauri dev`).
 */
describe("hub rings", () => {
  it("never take a click", () => {
    expect(ruleBody(css, ".hub-rings")).toMatch(/pointer-events:\s*none/);
    // The orb's halo reaches 70 px past it at z-index 3: same hazard, not yet hit.
    expect(ruleBody(css, ".orb")).toMatch(/pointer-events:\s*none/);
  });
});
