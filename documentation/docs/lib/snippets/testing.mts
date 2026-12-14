// Helpers for the tests of the tools.

import type { Snippet } from '../retrieval/types.ts';

/** The value, or an error that names what is missing, so a failing test says what it did not find. */
export function must<T>(value: T | null | undefined, what: string): T {
  if (value === null || value === undefined) throw new Error(`missing: ${what}`);
  return value;
}

/** A record with the given fields, and empty values for the others. */
export const fixtureRecord = (fields: Partial<Snippet> & { id: string }): Snippet => ({
  kind: 'prose', authority: 'descriptive', repo: 'nym', path: '', title: '', body: '', hash: '', refs: [], meta: {}, ...fields,
});
