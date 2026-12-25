import type { Position, Span } from "../sdk/wire.ts";

const NON_ASCII = /[^\u0000-\u007f]/;

/** The lines of a text. A column counts UTF-8 bytes, as the protocol says. */
export class Lines {
  readonly text: string;
  readonly starts: number[];
  private readonly ascii: boolean;
  private bytes: Uint32Array | undefined;

  constructor(text: string) {
    this.text = text;
    this.ascii = !NON_ASCII.test(text);
    // A byte order mark stands before the first line and is no part of it.
    const starts = [text.startsWith("\uFEFF") ? 1 : 0];
    for (let i = 0; i < text.length; i++) {
      if (text.charCodeAt(i) === 10) starts.push(i + 1);
    }
    this.starts = starts;
  }

  /** The 1-based line and byte column of a UTF-16 offset. */
  position(offset: number): Position {
    const at = Math.max(0, Math.min(offset, this.text.length));
    let low = 0;
    let high = this.starts.length - 1;
    while (low < high) {
      const mid = (low + high + 1) >> 1;
      if ((this.starts[mid] ?? 0) <= at) low = mid;
      else high = mid - 1;
    }
    const start = this.starts[low] ?? 0;
    const col = this.ascii ? at - start : Buffer.byteLength(this.text.slice(start, at));
    return { line: low + 1, col: col + 1 };
  }

  /** The byte a UTF-16 offset is at, from the start of the text; the table is made once. */
  offset(at: number): number {
    if (this.ascii) return at;
    if (this.bytes === undefined) {
      this.bytes = new Uint32Array(this.text.length + 1);
      let byte = 0;
      for (let i = 0; i < this.text.length; i++) {
        this.bytes[i] = byte;
        const code = this.text.charCodeAt(i);
        // Each half of a surrogate pair counts two of the four bytes of its character.
        byte += code < 0x80 ? 1 : code < 0x800 || (code >= 0xd800 && code < 0xe000) ? 2 : 3;
      }
      this.bytes[this.text.length] = byte;
    }
    return this.bytes[at] ?? 0;
  }

  span(start: number, end: number): Span {
    return { start: this.position(start), end: this.position(Math.max(start, end)) };
  }

  /** The 1-based line of an offset. */
  line(offset: number): number {
    return this.position(offset).line;
  }
}
