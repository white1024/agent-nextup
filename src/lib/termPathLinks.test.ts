import { describe, expect, it, vi } from "vitest";
import type { ILink, Terminal } from "@xterm/xterm";

import { PathLinkProvider, toRange, windowedLineStrings } from "./termPathLinks";

/**
 * A buffer laid out the way xterm lays one out, as far as the copied mapping
 * cares: a CJK character takes two cells (the second empty, width 0); one that
 * would start in the last column leaves that cell blank (width 1) and wraps;
 * a soft-wrapped row is `isWrapped`; `translateToString` skips the second half
 * of a wide character and writes a blank cell as a space.
 */
function fakeTerm(texts: string[], cols: number): Terminal {
  type Cell = { chars: string; width: number };
  const rows: { cells: Cell[]; isWrapped: boolean }[] = [];
  const blank = (): Cell => ({ chars: "", width: 1 });
  for (const text of texts) {
    let row = { cells: [] as Cell[], isWrapped: false };
    rows.push(row);
    for (const ch of text) {
      const wide = ch.codePointAt(0)! >= 0x3000; // every CJK test character is past here
      const need = wide ? 2 : 1;
      if (row.cells.length + need > cols) {
        while (row.cells.length < cols) row.cells.push(blank());
        row = { cells: [], isWrapped: true };
        rows.push(row);
      }
      row.cells.push({ chars: ch, width: need });
      if (wide) row.cells.push({ chars: "", width: 0 });
    }
  }
  for (const r of rows) while (r.cells.length < cols) r.cells.push(blank());

  const line = (r: (typeof rows)[number]) => ({
    length: cols,
    isWrapped: r.isWrapped,
    getCell(i: number, into: { set(c: Cell): void }) {
      into.set(r.cells[i]);
      return into;
    },
    translateToString(trimRight: boolean) {
      let s = "";
      for (let i = 0; i < cols; i += r.cells[i].width || 1) s += r.cells[i].chars || " ";
      return trimRight ? s.replace(/ +$/, "") : s;
    },
  });
  const nullCell = () => {
    let cur: Cell = blank();
    return {
      set(c: Cell) {
        cur = c;
      },
      getChars: () => cur.chars,
      getWidth: () => cur.width,
    };
  };
  return {
    buffer: {
      active: {
        getLine: (y: number) => (rows[y] ? line(rows[y]) : undefined),
        getNullCell: nullCell,
      },
    },
  } as unknown as Terminal;
}

/** The cells a range covers, read back as text. */
function cellsOf(term: Terminal, cols: number, r: ILink["range"]): string {
  const buf = term.buffer.active;
  const cell = buf.getNullCell();
  let s = "";
  for (let y = r.start.y; y <= r.end.y; y++) {
    const ln = buf.getLine(y - 1)!;
    const from = y === r.start.y ? r.start.x - 1 : 0;
    const to = y === r.end.y ? r.end.x - 1 : cols - 1;
    for (let x = from; x <= to; x++) s += ln.getCell(x, cell)!.getChars();
  }
  return s;
}

describe("toRange (the copied cell mapping)", () => {
  it("maps a span on a plain line", () => {
    const texts = ["see src/a.ts:12 now"];
    const term = fakeTerm(texts, 40);
    const r = toRange(term, 0, 4, 15)!;
    expect(r).toEqual({ start: { x: 5, y: 1 }, end: { x: 15, y: 1 } });
    expect(cellsOf(term, 40, r)).toBe("src/a.ts:12");
  });

  it("counts a CJK character as one unit but two cells", () => {
    const texts = ["修改了src/a.ts的設定"];
    const term = fakeTerm(texts, 40);
    const r = toRange(term, 0, 3, 11)!;
    expect(r.start).toEqual({ x: 7, y: 1 });
    expect(cellsOf(term, 40, r)).toBe("src/a.ts");
  });

  it("follows a path across soft-wrapped rows", () => {
    const texts = ["ab src/views/Terminal.tsx"];
    const term = fakeTerm(texts, 10);
    const [lines, top] = windowedLineStrings(1, term);
    expect([lines.join(""), top]).toEqual(["ab src/views/Terminal.tsx", 0]);
    const r = toRange(term, top, 3, 25)!;
    expect(r).toEqual({ start: { x: 4, y: 1 }, end: { x: 5, y: 3 } });
    expect(cellsOf(term, 10, r)).toBe("src/views/Terminal.tsx");
  });

  // The case the copy exists for: a wide character that did not fit in the
  // last column, leaving a blank cell the trimmed string does not contain.
  it("stays aligned past an early-wrapped wide character", () => {
    const texts = ["abc/設計.md"];
    const term = fakeTerm(texts, 5);
    const [lines, top] = windowedLineStrings(1, term);
    expect(lines.join("")).toBe("abc/設計.md");
    const r = toRange(term, top, 0, 9)!;
    expect(r.end).toEqual({ x: 2, y: 3 });
    expect(cellsOf(term, 5, r)).toBe("abc/設計.md");
  });
});

describe("PathLinkProvider", () => {
  const provide = (p: PathLinkProvider, y: number) =>
    new Promise<ILink[] | undefined>((done) => p.provideLinks(y, done));

  it("links the first reading the backend confirms, with its answer as the target", async () => {
    const term = fakeTerm(["修改了src/a.ts的設定 and/or"], 60);
    const resolve = vi.fn(async (qs: string[]) =>
      qs.map((q) => (q === "src/a.ts" ? "C:\\w\\src\\a.ts" : null)),
    );
    const activate = vi.fn();
    const links = (await provide(new PathLinkProvider(term, { resolve, activate }), 1))!;
    expect(resolve).toHaveBeenCalledTimes(1);
    expect(resolve.mock.calls[0][0]).toEqual([
      "修改了src/a.ts的設定",
      "修改了src/a.ts",
      "src/a.ts的設定",
      "src/a.ts",
      "and/or",
    ]);
    expect(links).toHaveLength(1);
    expect(links[0].text).toBe("C:\\w\\src\\a.ts");
    expect(links[0].range.start).toEqual({ x: 7, y: 1 });
    links[0].activate({} as MouseEvent, links[0].text);
    expect(activate).toHaveBeenCalledWith(expect.anything(), "C:\\w\\src\\a.ts");
  });

  it("asks nothing for a line with no path-shaped text", async () => {
    const resolve = vi.fn();
    const links = await provide(
      new PathLinkProvider(fakeTerm(["all done, 42 tests"], 40), { resolve, activate: vi.fn() }),
      1,
    );
    expect(links).toBeUndefined();
    expect(resolve).not.toHaveBeenCalled();
  });

  it("links nothing when the lookup fails", async () => {
    const resolve = vi.fn(() => Promise.reject(new Error("session gone")));
    const p = new PathLinkProvider(fakeTerm(["src/a.ts"], 40), { resolve, activate: vi.fn() });
    expect(await provide(p, 1)).toBeUndefined();
  });

  it("does not answer for a pane that has gone", async () => {
    let release: (v: (string | null)[]) => void = () => {};
    const resolve = () => new Promise<(string | null)[]>((r) => (release = r));
    const p = new PathLinkProvider(fakeTerm(["src/a.ts"], 40), { resolve, activate: vi.fn() });
    const callback = vi.fn();
    p.provideLinks(1, callback);
    p.dispose();
    release(["C:\\w\\src\\a.ts"]);
    await new Promise((r) => setTimeout(r, 0));
    expect(callback).not.toHaveBeenCalled();
  });
});
