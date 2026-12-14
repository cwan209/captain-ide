import { expect, expectTypeOf, test } from 'vitest';
import {
  CaptainError,
  METHODS,
  newId,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  type Transport,
} from '../src/index.ts';

test('Transport.call is typed by the method table', async () => {
  const calls: string[] = [];
  const call = <M extends MethodName>(method: M, params: ParamsOf<M>): Promise<ResultOf<M>> => {
    calls.push(method);
    // A daemon-side handler would validate exactly like this.
    METHODS[method].params.parse(params);
    return Promise.reject(new CaptainError('not_found', 'fake'));
  };
  const transport: Pick<Transport, 'call'> = { call };

  await expect(transport.call('task.get', { id: 't_7f3a' })).rejects.toThrow(CaptainError);
  await expect(
    transport.call('task.update', {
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
