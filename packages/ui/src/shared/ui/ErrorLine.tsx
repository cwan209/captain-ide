import type { CaptainError } from '@captain/protocol';

/** One-line error with the daemon's hint, if any. Text only: never rendered as HTML. */
export function ErrorLine(props: { error: CaptainError | undefined }) {
  if (props.error === undefined) return null;
  return (
    <p className="error-line" role="alert">
      {props.error.message}
      {props.error.hint === undefined ? null : <span className="muted"> · {props.error.hint}</span>}
    </p>
  );
}
