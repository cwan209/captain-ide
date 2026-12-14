import { z } from 'zod';

/** Error codes and their CLI exit codes (§10.3). Exit 0 is success, 1 is reserved for bugs. */
export const ERROR_EXIT_CODES = {
  internal: 1,
  usage: 2,
  not_found: 3,
  conflict: 4, // CAS: data carries the current value
  forbidden: 5,
  daemon_unavailable: 6,
  version_mismatch: 6,
  validation: 7, // data carries the failing fields
  timeout: 8, // data carries a cursor to continue waiting
  confirm_required: 9, // destructive call without --yes
  ambiguous_id: 2,
} as const;

export type ErrorCode = keyof typeof ERROR_EXIT_CODES;
export const ErrorCodeSchema = z.enum(Object.keys(ERROR_EXIT_CODES) as [ErrorCode, ...ErrorCode[]]);

export const ErrorBodySchema = z.object({
  code: ErrorCodeSchema,
  message: z.string(),
  hint: z.string().optional(),
  data: z.unknown().optional(),
});
export type ErrorBody = z.infer<typeof ErrorBodySchema>;

export class CaptainError extends Error {
  override readonly name = 'CaptainError';
  readonly code: ErrorCode;
  readonly hint: string | undefined;
  readonly data: unknown;

  // Plain fields, not parameter properties: Node runs these sources with type stripping only.
  constructor(code: ErrorCode, message: string, hint?: string, data?: unknown) {
    super(message);
    this.code = code;
    this.hint = hint;
    this.data = data;
  }

  get exitCode(): number {
    return ERROR_EXIT_CODES[this.code];
  }

  toBody(): ErrorBody {
    return {
      code: this.code,
      message: this.message,
      ...(this.hint === undefined ? {} : { hint: this.hint }),
      ...(this.data === undefined ? {} : { data: this.data }),
    };
  }

  static fromBody(body: ErrorBody): CaptainError {
    return new CaptainError(body.code, body.message, body.hint, body.data);
  }
}
