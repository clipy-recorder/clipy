import { describe, expect, it } from "vitest";
import { readTar } from "../src/tar.js";

/** Build one 512-byte ustar header followed by the data, padded to a block. */
function entry(name: string, data: Buffer, type = "0", prefix = ""): Buffer {
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, "utf8");
  header.write(data.length.toString(8).padStart(11, "0"), 124, "ascii");
  header.write(type, 156, "ascii");
  header.write(prefix, 345, 155, "utf8");
  const padded = Buffer.alloc(Math.ceil(data.length / 512) * 512);
  data.copy(padded);
  return Buffer.concat([header, padded]);
}

const END = Buffer.alloc(1024);
const list = (buf: Buffer) => [...readTar(buf)].map((e) => [e.name, e.data.toString()]);

describe("readTar", () => {
  it("reads regular files in order and strips a leading ./", () => {
    const tar = Buffer.concat([entry("./a.txt", Buffer.from("one")), entry("b/c.txt", Buffer.from("two")), END]);
    expect(list(tar)).toEqual([["a.txt", "one"], ["b/c.txt", "two"]]);
  });

  it("skips directories", () => {
    const tar = Buffer.concat([entry("dir/", Buffer.alloc(0), "5"), entry("dir/f", Buffer.from("x")), END]);
    expect(list(tar)).toEqual([["dir/f", "x"]]);
  });

  it("joins the ustar prefix and name", () => {
    const tar = Buffer.concat([entry("f.txt", Buffer.from("x"), "0", "deep/dir"), END]);
    expect(list(tar)).toEqual([["deep/dir/f.txt", "x"]]);
  });

  it("uses a GNU long name for the next entry", () => {
    const long = "d/" + "x".repeat(150);
    const tar = Buffer.concat([
      entry("././@LongLink", Buffer.from(long + "\0"), "L"),
      entry("short", Buffer.from("data")),
      END,
    ]);
    expect(list(tar)).toEqual([[long, "data"]]);
  });

  it("uses a pax path record for the next entry", () => {
    const record = " path=pax/name.txt\n";
    const len = record.length + String(record.length).length + (String(record.length + 2).length > String(record.length).length ? 1 : 0);
    const tar = Buffer.concat([
      entry("PaxHeader", Buffer.from(`${len}${record}`), "x"),
      entry("ignored", Buffer.from("data")),
      END,
    ]);
    expect(list(tar)).toEqual([["pax/name.txt", "data"]]);
  });

  it("stops at the end-of-archive marker", () => {
    const tar = Buffer.concat([entry("a", Buffer.from("1")), END, entry("after", Buffer.from("2"))]);
    expect(list(tar)).toEqual([["a", "1"]]);
  });

  it("throws on an archive cut off in the middle of a file", () => {
    const tar = Buffer.concat([entry("big.bin", Buffer.alloc(1000, 1)), END]);
    expect(() => list(tar.subarray(0, 512 + 600))).toThrow(/Truncated tar archive/);
  });
});
