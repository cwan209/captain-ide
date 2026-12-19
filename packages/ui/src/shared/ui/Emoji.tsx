/**
 * The emoji in front of a button's label, as on the TUI's buttons (Luke 12/19). Hidden from screen
 * readers, so a button's accessible name stays its words.
 */
export function Emoji(props: { e: string }) {
  return (
    <span className="emoji" aria-hidden="true">
      {props.e}{' '}
    </span>
  );
}
