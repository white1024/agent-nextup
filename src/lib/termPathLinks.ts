/**
 * The xterm link provider for file paths (D178). `termLinks.ts` proposes path
 * readings from a line's text; this turns the ones the backend confirms into
 * xterm links over the right cells.
 *
 * Why not a second `WebLinksAddon` with a path pattern: the addon drops every
 * match that does not parse as a URL with a host (its `isUrl`), and it exports
 * nothing but the addon. What it does that is hard — gather a line and the
 * lines it soft-wraps into, then map a string index back to a cell when wide
 * characters (CJK takes two cells, one UTF-16 unit) and wrap points are in the
 * way — is copied below from its `LinkComputer`, unchanged in substance, so
 * there is no second implementation of the part D177 declined to rewrite.
 *
 * Plain module: the backend call and the reveal are handed in by
 * views/Terminal.tsx (layering.test).
 */

import type { ILink, ILinkProvider, IViewportRange, Terminal } from "@xterm/xterm";

import { pathCandidates } from "./termLinks";

export interface PathLinkHandlers {
  /** Look the readings up; one answer per query, the absolute path or null. */
  resolve(queries: string[]): Promise<(string | null)[]>;
  /** A click on a confirmed path; `target` is the backend's absolute path. */
  activate(event: MouseEvent, target: string): void;
  hover?(event: MouseEvent, target: string): void;
  leave?(): void;
}

export class PathLinkProvider implements ILinkProvider {
  private disposed = false;

  constructor(
    private readonly term: Terminal,
    private readonly handlers: PathLinkHandlers,
  ) {}

  /** The answer to a hover can land after the pane is gone. */
  dispose(): void {
    this.disposed = true;
  }

  provideLinks(y: number, callback: (links: ILink[] | undefined) => void): void {
    const [lines, top] = windowedLineStrings(y - 1, this.term);
    const runs = pathCandidates(lines.join(""));
    if (runs.length === 0) {
      callback(undefined);
      return;
    }
    this.handlers.resolve(runs.flat().map((r) => r.query)).then(
      (found) => {
        if (this.disposed) return;
        const links: ILink[] = [];
        let k = 0;
        for (const run of runs) {
          let pick: { start: number; end: number; target: string } | null = null;
          for (const reading of run) {
            const target = found[k++];
            if (pick === null && target) pick = { ...reading, target };
          }
          if (pick === null) continue;
          const range = toRange(this.term, top, pick.start, pick.end);
          if (range === null) continue;
          const { target } = pick;
          links.push({
            range,
            text: target,
            activate: (ev) => this.handlers.activate(ev, target),
            hover: (ev) => this.handlers.hover?.(ev, target),
            leave: () => this.handlers.leave?.(),
          });
        }
        callback(links.length > 0 ? links : undefined);
      },
      () => {
        if (!this.disposed) callback(undefined);
      },
    );
  }
}

/** A `[start, end)` string span of the windowed line as an xterm range
 *  (1-based, end inclusive), or null when it runs off the buffer. */
export function toRange(
  term: Terminal,
  top: number,
  start: number,
  end: number,
): IViewportRange | null {
  const [sy, sx] = mapStrIdx(term, top, 0, start);
  const [ey, ex] = mapStrIdx(term, sy, sx, end - start);
  if (sy === -1 || sx === -1 || ey === -1 || ex === -1) return null;
  return { start: { x: sx + 1, y: sy + 1 }, end: { x: ex, y: ey + 1 } };
}

// ── Copied from @xterm/addon-web-links 0.12.0, src/WebLinkProvider.ts ──────
// (LinkComputer._getWindowedLineStrings and ._mapStrIdx). Copyright (c) 2019
// The xterm.js authors, MIT licence. Only the shape changed: free functions,
// and `buffer.active` taken from the terminal passed in.

/**
 * The line at `lineIndex` (0-based) joined with the lines it soft-wraps from
 * and into. Expansion stops at a line with a space or past 2048 characters.
 * Returns the line strings and the index of the top one.
 *
 * Lines are pulled with trimRight on purpose, to match across a wide character
 * that wrapped early; that breaks the 1:1 string-to-cell mapping, which
 * `mapStrIdx` corrects for.
 */
export function windowedLineStrings(lineIndex: number, term: Terminal): [string[], number] {
  const buf = term.buffer.active;
  let line = buf.getLine(lineIndex);
  let topIdx = lineIndex;
  let bottomIdx = lineIndex;
  let length = 0;
  let content = "";
  const lines: string[] = [];

  if (line) {
    const currentContent = line.translateToString(true);

    if (line.isWrapped && currentContent[0] !== " ") {
      length = 0;
      while ((line = buf.getLine(--topIdx)) && length < 2048) {
        content = line.translateToString(true);
        length += content.length;
        lines.push(content);
        if (!line.isWrapped || content.indexOf(" ") !== -1) break;
      }
      lines.reverse();
    }

    lines.push(currentContent);

    length = 0;
    while ((line = buf.getLine(++bottomIdx)) && line.isWrapped && length < 2048) {
      content = line.translateToString(true);
      length += content.length;
      lines.push(content);
      if (content.indexOf(" ") !== -1) break;
    }
  }
  return [lines, topIdx];
}

/**
 * Walk `stringIndex` UTF-16 units forward from cell `(lineIndex, rowIndex)`
 * and return the cell reached as `[lineIndex, columnIndex]`, 0-based — or
 * `[-1, -1]` when the walk runs into a line that does not exist.
 */
export function mapStrIdx(
  term: Terminal,
  lineIndex: number,
  rowIndex: number,
  stringIndex: number,
): [number, number] {
  const buf = term.buffer.active;
  const cell = buf.getNullCell();
  let start = rowIndex;
  while (stringIndex) {
    const line = buf.getLine(lineIndex);
    if (!line) return [-1, -1];
    for (let i = start; i < line.length; ++i) {
      line.getCell(i, cell);
      const chars = cell.getChars();
      const width = cell.getWidth();
      if (width) {
        stringIndex -= chars.length || 1;
        // An early-wrapped wide character: the last cell is left empty
        // (chars '', width 1) and the next, wrapped, line starts with the
        // two-cell character. The trimRight above dropped that empty cell
        // from the string, so give its unit back.
        if (i === line.length - 1 && chars === "") {
          const next = buf.getLine(lineIndex + 1);
          if (next && next.isWrapped) {
            next.getCell(0, cell);
            if (cell.getWidth() === 2) stringIndex += 1;
          }
        }
      }
      if (stringIndex < 0) return [lineIndex, i];
    }
    lineIndex++;
    start = 0;
  }
  return [lineIndex, start];
}
