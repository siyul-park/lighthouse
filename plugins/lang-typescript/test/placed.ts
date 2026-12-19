import type { Fragment, Node, Reference } from "../src/sdk/wire.ts";

/** A reference with the holder its group states. */
export type Placed = Reference & { from: Node };

/** The references of a fragment one by one, each with its holder. */
export function placed(fragment: Fragment): Placed[] {
  return (fragment.references ?? []).flatMap((holder) =>
    holder.references.map((reference) => ({ ...reference, from: holder.from })),
  );
}
