// ---- banner ----
export function banner(): void {}

// plain
/** doc */
export function doc(): void {} // trails

/* a */ export function same(): void {} // t

export function one(): void {} export function two(): void {} // trails two

export enum E {
  Red, // red
  Green, // green
  // last
}
export const o = {
  // key
  k: 1, // k
};
// for x
export const x = 1, y = 2; // xy
/// <reference path="a" />
// after ref
export class C {
  // f
  f = 1; // trails f
  /** m */
  // plain m
  m(): void {}
  // end
}
