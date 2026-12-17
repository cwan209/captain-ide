import { Markdown } from '../../shared/ui/Markdown.tsx';

/**
 * One chat bubble's text. Captain writes Markdown, so its text goes through the same renderer as
 * PLAN.md (React elements only, never innerHTML). The person's own words stay exactly as typed:
 * `**` or a leading `-` they typed is what they meant to send.
 */
export function BubbleText(props: { who: 'you' | 'captain'; text: string; said: boolean }) {
  const { who, text, said } = props;
  const cls = `dock-bubble ${who}${said ? ' said' : ''}`;
  if (who === 'you') return <div className={cls}>{text}</div>;
  return (
    <div className={`${cls} md`}>
      <Markdown source={text} />
    </div>
  );
}
