import { describe, expect, test } from 'vitest';
import { asksThePerson } from '../src/domains/scheduler/leaderQuestions.ts';

describe('asksThePerson', () => {
  test('a question or a request to decide in the last paragraph', () => {
    expect(asksThePerson('要加子任务还是去掉这条要求？需要你确认。')).toBe(true);
    expect(asksThePerson('Status: 2 of 3 done.\n\nShould I add a subtask for the changelog?')).toBe(
      true,
    );
    expect(asksThePerson('Drafted a fix. Please approve it with capi plan approve.')).toBe(true);
    expect(asksThePerson('计划已写好，需要你确认后再开始。')).toBe(true);
    expect(asksThePerson('新增子任务要你批准：请批准 t_1。')).toBe(true);
    expect(asksThePerson('两个方案都可行，现在需要你确认用哪个。')).toBe(true);
  });

  test('status, or a question only earlier in the turn', () => {
    expect(asksThePerson('Subtasks are running; nothing needs you.')).toBe(false);
    expect(asksThePerson('Why did A1 fail? The test was flaky.\n\nRestarted its worker.')).toBe(
      false,
    );
    expect(asksThePerson('检查通过，等待下一条消息。')).toBe(false);
    // Two progress reports a Haiku leader ended its turns with (Mac mini 12/17).
    expect(
      asksThePerson(
        '两个子任务已经在运行中。\n\n按规则，其余的（包括所有 verify_fail）用 `capi ask route ... --route-to user` 交给你决定。我现在结束本轮，等待下一条消息。',
      ),
    ).toBe(false);
    expect(
      asksThePerson(
        '已按你的回答加了一个子任务。\n\n这个子任务已批准，由 Captain 启动 worker。k1 的原 worker 已经退出，我没有直接给它发消息。',
      ),
    ).toBe(false);
    expect(asksThePerson('暂时不需要你确认什么。')).toBe(false);
    expect(
      asksThePerson(
        '写 j2.txt 已完成。\n\n如果校验通过，本任务的两个文件都已就位。如果校验失败，我会按规则判断处理方式，并在需要你决定时转交给你。',
      ),
    ).toBe(false);
  });
});
