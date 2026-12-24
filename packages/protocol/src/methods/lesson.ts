import { z } from 'zod';
import { LessonSchema, LessonStateSchema } from '../entities/lesson.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY, USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/**
 * Lessons from finished tasks, since 1.56. The daemon notes them unless `lessons.enabled`
 * is false in config.json; only the person rewords or drops one, or a wrong one would steer every
 * later task.
 */
export const lessonMethods = defineMethods('lesson', {
  list: method({
    summary: 'What finished tasks taught, those waiting for you first.',
    params: z.object({
      state: LessonStateSchema.optional(),
      repo: z.string().min(1).optional(),
      /** Only those the agents of this task got. Since 1.69. */
      givenTo: IdRefSchema.optional(),
    }),
    result: z.object({ items: z.array(LessonSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi lesson list', 'capi lesson list --given-to t_4a1b'] },
  }),

  keep: method({
    summary:
      'Give a lesson to later tasks in its repository, in your own words with --title or --body. Also changes one you kept before.',
    params: z.object({
      id: IdRefSchema,
      title: z.string().min(1).max(200).optional(),
      body: z.string().min(1).max(2000).optional(),
    }),
    result: z.object({ lesson: LessonSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['id'],
      examples: [
        'capi lesson keep l_4a1b',
        'capi lesson keep l_4a1b --body "Only for staff pages"',
      ],
    },
  }),

  drop: method({
    summary: 'Delete a lesson for good, proposed or kept.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ id: z.string() }),
    mutates: true,
    perm: USER_ONLY,
    cli: { positional: ['id'], examples: ['capi lesson drop l_4a1b'] },
  }),
});
