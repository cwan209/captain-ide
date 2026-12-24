import { expect, expectTypeOf, test } from 'vitest';
import {
  CaptainError,
  isMethodName,
  METHODS,
  newId,
  type MethodName,
  type ParamsOf,
  type ResultOf,
} from '../src/index.ts';

test('a call is typed by the method table', async () => {
  const calls: string[] = [];
  const call = <M extends MethodName>(method: M, params: ParamsOf<M>): Promise<ResultOf<M>> => {
    calls.push(method);
    // A daemon-side handler would validate exactly like this.
    METHODS[method].params.parse(params);
    return Promise.reject(new CaptainError('not_found', 'fake'));
  };

  await expect(call('task.get', { id: 't_7f3a' })).rejects.toThrow(CaptainError);
  await expect(
    call('task.update', {
      id: newId('task'),
      expectVersion: 3,
      patch: { intent: 'done' },
    }),
  ).rejects.toThrow('fake');
  expect(calls).toEqual(['task.get', 'task.update']);

  expectTypeOf<ParamsOf<'task.update'>>().toHaveProperty('expectVersion');
  expectTypeOf<ResultOf<'run.send'>['outcome']>().toEqualTypeOf<
    'delivered' | 'queued' | 'asked_user'
  >();
});

test('isMethodName knows the table, not what every object has', () => {
  expect(isMethodName('task.get')).toBe(true);
  expect(isMethodName('toString')).toBe(false);
});
