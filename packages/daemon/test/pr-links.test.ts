import { describe, expect, test } from 'vitest';
import { prsIn } from '../src/domains/subscriptions/index.ts';

describe('PR URLs in an agent’s last message (#105)', () => {
  test('each PR once, keyed like the github-pr source', () => {
    expect(
      prsIn(
        'Opened https://github.com/acme/app/pull/9 and https://github.com/acme/app/pull/9/files; see also https://github.com/o.r/x-y/pull/12#discussion',
      ),
    ).toEqual([
      { key: 'acme/app#9', url: 'https://github.com/acme/app/pull/9' },
      { key: 'o.r/x-y#12', url: 'https://github.com/o.r/x-y/pull/12' },
    ]);
    expect(prsIn('no links here, github.com/acme/app/issues/3')).toEqual([]);
  });
});
