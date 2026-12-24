import type { ReleaseInfo } from "@/lib/github";
import { HeroDownload } from "@/components/DownloadButtons";
import { Shot } from "@/components/Shot";
import aggregate from "@/shots/aggregate.webp";

const FACTS = [
  { value: "3 systems", detail: "Windows, macOS and Linux, including ARM64 Macs and Linux PCs" },
  { value: "11 languages", detail: "completions, diagnostics and go to definition in the editor" },
  { value: "6 databases", detail: "MongoDB, PostgreSQL, MySQL, SQL Server, SQLite, Redis" },
  { value: "0 telemetry", detail: "no account, no analytics, no crash reports" },
];

export function Hero({ release }: { release: ReleaseInfo | null }) {
  return (
    <section className="relative overflow-hidden px-5 pb-4 pt-32 sm:px-6 sm:pt-40">
      <div className="hero-glow pointer-events-none absolute inset-x-0 top-0 -z-10 h-[52rem]" />

      <div className="mx-auto flex max-w-4xl flex-col items-center text-center">
        <h1 className="text-balance font-display text-[2.6rem] font-semibold leading-[1.05] tracking-tight sm:text-6xl md:text-7xl">
          Supervise every repo, terminal and AI agent from one window.
        </h1>
        <p className="mt-7 max-w-2xl text-pretty text-lg leading-relaxed text-muted">
          See the state of all your Git projects, work in real terminals, and know which Claude Code
          or Codex session is still running. Free and open source.
        </p>
        <div className="mt-9">
          <HeroDownload release={release} />
        </div>
      </div>

      <div className="mx-auto mt-16 max-w-[1200px] sm:mt-20">
        <Shot
          src={aggregate}
          preload
          alt="Gitpervisor with 17 projects in the sidebar, a file tree, and five terminals from four projects tiled side by side. Four AI sessions are working and one is done."
          className="h-[340px] w-full max-w-none object-cover object-[61%_0] sm:h-auto"
          sizes="(min-width: 1248px) 1200px, (min-width: 640px) 100vw, 610px"
        />
      </div>

      <dl className="mx-auto mt-16 grid max-w-[1200px] grid-cols-2 gap-x-6 gap-y-10 border-y border-line py-10 lg:grid-cols-4">
        {FACTS.map((f) => (
          <div key={f.value} className="lg:border-l lg:border-line lg:pl-8 lg:first:border-l-0 lg:first:pl-0">
            <dt className="font-display text-2xl font-semibold tracking-tight text-ink sm:text-[1.75rem]">
              {f.value}
            </dt>
            <dd className="mt-2 max-w-[16rem] text-sm leading-relaxed text-muted">{f.detail}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
