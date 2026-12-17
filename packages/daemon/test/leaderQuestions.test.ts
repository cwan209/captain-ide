import { describe, expect, test } from 'vitest';
import { asksThePerson } from '../src/domains/scheduler/leaderQuestions.ts';

describe('asksThePerson', () => {
  test('a question or a request to decide in the last paragraph', () => {
    expect(asksThePerson('要加子任务还是去掉这条要求？需要你确认。')).toBe(true);
    expect(asksThePerson('Status: 2 of 3 done.\n\nShould I add a subtask for the changelog?')).toBe(
      true,
    );
    expect(asksThePerson('Drafted a fix. Please approve it with capi plan approve.')).toBe(true);
  });

  test('status, or a question only earlier in the turn', () => {
    expect(asksThePerson('Subtasks are running; nothing needs you.')).toBe(false);
    expect(asksThePerson('Why did A1 fail? The test was flaky.\n\nRestarted its worker.')).toBe(
      false,
    );
    expect(asksThePerson('检查通过，等待下一条消息。')).toBe(false);
  });
});
