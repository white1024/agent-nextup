import { describe, expect, it } from "vitest";

import { MAX_PATH_RUNS, TERM_URL_REGEX, linkTarget, pathCandidates } from "./termLinks";

/** Every match the way the addon finds them: it rebuilds the pattern with the
 *  `g` flag and walks a line's text with exec(). */
function links(line: string): string[] {
  const rex = new RegExp(TERM_URL_REGEX.source, `${TERM_URL_REGEX.flags}g`);
  return [...line.matchAll(rex)].map((m) => m[0]);
}

describe("TERM_URL_REGEX", () => {
  it("finds a URL set off by spaces, as the stock pattern does", () => {
    expect(links("open https://localhost:3000/app?x=1 now")).toEqual([
      "https://localhost:3000/app?x=1",
    ]);
  });

  it("drops trailing ASCII punctuation, as the stock pattern does", () => {
    expect(links("see https://github.com/a/b.")).toEqual(["https://github.com/a/b"]);
    expect(links("(https://example.com/x)")).toEqual(["https://example.com/x"]);
  });

  // The reason this pattern exists (2026-12-06): Chinese prose puts full-width
  // punctuation, or the next word, straight after a URL.
  it("stops at full-width punctuation and CJK text", () => {
    expect(links("請打開 https://localhost:3000，然後登入")).toEqual(["https://localhost:3000"]);
    expect(links("網址：https://example.com/docs。")).toEqual(["https://example.com/docs"]);
    expect(links("見https://example.com/a說明")).toEqual(["https://example.com/a"]);
    expect(links("「https://example.com/q」")).toEqual(["https://example.com/q"]);
  });

  it("stops at curly quotes and ellipses", () => {
    expect(links("“https://example.com/z”")).toEqual(["https://example.com/z"]);
    expect(links("https://example.com/w…")).toEqual(["https://example.com/w"]);
  });

  it("finds two on one line", () => {
    expect(links("https://a.example/1 和 https://b.example/2")).toEqual([
      "https://a.example/1",
      "https://b.example/2",
    ]);
  });
});

describe("linkTarget", () => {
  it("passes http and https through, normalized", () => {
    expect(linkTarget("https://example.com")).toBe("https://example.com/");
    expect(linkTarget("http://localhost:1420/x?y=1")).toBe("http://localhost:1420/x?y=1");
  });

  it("refuses every other scheme and anything unparseable", () => {
    expect(linkTarget("javascript:alert(1)")).toBeNull();
    expect(linkTarget("file:///C:/Windows/System32/calc.exe")).toBeNull();
    expect(linkTarget("vscode://file/c:/x")).toBeNull();
    expect(linkTarget("not a url")).toBeNull();
    expect(linkTarget("")).toBeNull();
  });
});

describe("pathCandidates", () => {
  /** The first-choice query of each run. */
  const firsts = (line: string) => pathCandidates(line).map((run) => run[0].query);
  /** Every reading of the one run in `line`, as [shown text, query]. */
  const readings = (line: string) => {
    const runs = pathCandidates(line);
    expect(runs).toHaveLength(1);
    return runs[0].map((r) => [line.slice(r.start, r.end), r.query]);
  };

  it("finds paths the way agent and compiler output prints them", () => {
    expect(firsts("⏺ Read(src/views/Terminal.tsx)")).toEqual(["src/views/Terminal.tsx"]);
    expect(firsts(String.raw`error in C:\work\notes.md now`)).toEqual([String.raw`C:\work\notes.md`]);
    expect(firsts("updated README.md and .gitignore")).toEqual(["README.md", ".gitignore"]);
    expect(firsts("`src/a.ts`, **docs/b.md**")).toEqual(["src/a.ts", "docs/b.md"]);
  });

  it("underlines a line suffix but looks up the path without it", () => {
    expect(readings("at src/a.ts:12:5")).toEqual([["src/a.ts:12:5", "src/a.ts"]]);
    expect(readings("src/a.ts:12: error")).toEqual([["src/a.ts:12", "src/a.ts"]]);
  });

  it("peels sentence punctuation off the ends", () => {
    expect(readings("see src/a.ts.")).toEqual([["src/a.ts", "src/a.ts"]]);
    expect(readings("file: docs/b.md:")).toEqual([["docs/b.md", "docs/b.md"]]);
  });

  it("leaves what is not path-shaped alone", () => {
    expect(pathCandidates("v1.2.0 ... / e.g. done")).toEqual([
      [{ start: 13, end: 16, query: "e.g" }],
    ]);
    expect(pathCandidates("Makefile LICENSE 42")).toEqual([]);
  });

  it("leaves URLs to the URL link", () => {
    expect(pathCandidates("open https://example.com/a/b.md now")).toEqual([]);
    expect(pathCandidates("請打開 https://localhost:3000，然後登入")).toEqual([]);
  });

  // Why a run has several readings: the filesystem, not the text, knows where
  // a path stops when CJK letters touch it.
  it("offers a run with and without the CJK letters touching it", () => {
    expect(readings("修改了src/a.ts的設定")).toEqual([
      ["修改了src/a.ts的設定", "修改了src/a.ts的設定"],
      ["修改了src/a.ts", "修改了src/a.ts"],
      ["src/a.ts的設定", "src/a.ts的設定"],
      ["src/a.ts", "src/a.ts"],
    ]);
    expect(readings("見docs/設計.md的說明").pop()).toEqual(["docs/設計.md", "docs/設計.md"]);
    expect(readings("路徑:src/a.ts").pop()).toEqual(["src/a.ts", "src/a.ts"]);
  });

  it("ends a run at CJK punctuation, as at a space", () => {
    expect(firsts("見「src/a.ts」。改好了")).toEqual(["src/a.ts"]);
    expect(firsts("檔案：docs/設計.md，請看")).toEqual(["docs/設計.md"]);
  });

  it("reads at most MAX_PATH_RUNS runs from one line", () => {
    const line = Array.from({ length: MAX_PATH_RUNS + 4 }, (_, i) => `f${i}.md`).join(" ");
    expect(pathCandidates(line)).toHaveLength(MAX_PATH_RUNS);
  });
});
