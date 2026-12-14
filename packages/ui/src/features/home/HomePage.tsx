import { NeedsYou } from './NeedsYou.tsx';
import { TaskList } from './TaskList.tsx';

export function HomePage() {
  return (
    <div className="home">
      <NeedsYou />
      <TaskList />
    </div>
  );
}
