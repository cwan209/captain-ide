import { CaptainDock } from '../captain-dock/CaptainDock.tsx';
import { CaptainStatus } from './CaptainStatus.tsx';
import { NeedsYou } from './NeedsYou.tsx';
import { TaskList } from './TaskList.tsx';

/**
 * Three areas (design home): left = Captain status + Needs you, center = tasks then the Captain
 * dock, right = artifacts (later). Other features mount into these areas, not around them.
 */
export function HomePage() {
  return (
    <div className="home">
      <aside className="home-left" aria-label="Captain and Needs you">
        <CaptainStatus />
        <NeedsYou />
      </aside>
      <section className="home-center">
        <TaskList />
        <CaptainDock />
      </section>
    </div>
  );
}
