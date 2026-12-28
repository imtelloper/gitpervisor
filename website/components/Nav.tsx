import { GitHubIcon } from "@/components/icons";
import { GITHUB_URL } from "@/lib/github";

const LINKS = [
  { href: "#agents", label: "Agents" },
  { href: "#git", label: "Git" },
  { href: "#remote", label: "Remote" },
  { href: "#tools", label: "Tools" },
  { href: "#editors", label: "Editors" },
];

export function Nav() {
  return (
    <header className="fixed inset-x-0 top-0 z-50 border-b border-line/70 bg-base/85 backdrop-blur-md">
      <div className="mx-auto flex h-16 max-w-[1248px] items-center justify-between gap-4 px-5 sm:px-6">
        <a href="#top" className="flex items-center gap-2.5">
          <img src="/logo.png" alt="" width={28} height={28} className="h-7 w-7 rounded-lg" />
          <span className="font-display font-semibold text-ink">Gitpervisor</span>
        </a>

        <nav aria-label="Primary" className="hidden items-center gap-1 md:flex">
          {LINKS.map((l) => (
            <a
              key={l.href}
              href={l.href}
              className="rounded-md px-3.5 py-2 text-sm text-muted transition hover:text-ink"
            >
              {l.label}
            </a>
          ))}
        </nav>

        <div className="flex items-center gap-2">
          <a
            href={GITHUB_URL}
            target="_blank"
            rel="noopener noreferrer"
            aria-label="Gitpervisor on GitHub"
            className="grid h-10 w-10 place-items-center rounded-lg text-muted transition hover:bg-card hover:text-ink"
          >
            <GitHubIcon className="h-5 w-5" />
          </a>
          <a
            href="#download"
            className="inline-flex h-10 items-center rounded-lg bg-ink px-4 text-sm font-medium text-ink-invert transition hover:bg-white"
          >
            Download
          </a>
        </div>
      </div>
    </header>
  );
}
