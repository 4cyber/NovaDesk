/**
 * On-screen keyboard of touch devices. Android keyboards compose words and
 * autocorrect them, so key events say little (key "Unidentified"): instead the
 * hidden field's text is compared before and after each change, and the
 * difference is sent as Backspaces plus typed text.
 */

/** The field always starts with this, so Backspace has something to delete.
 *  Non-breaking spaces: keyboards do not turn them into ". " on a double space. */
export const KB_SENTINEL = ' '.repeat(8);

export interface KbEdit {
  /** Characters to delete before the cursor. */
  deleted: number;
  /** Text to type after deleting. */
  text: string;
}

/** What turned `prev` into `next`, assuming the cursor stays at the end. */
export function kbDiff(prev: string, next: string): KbEdit {
  const max = Math.min(prev.length, next.length);
  let common = 0;
  while (common < max && prev[common] === next[common]) common++;
  return { deleted: prev.length - common, text: next.slice(common) };
}
