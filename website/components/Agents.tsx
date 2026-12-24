import { Section, SectionHead } from "@/components/Section";
import { Shot } from "@/components/Shot";
import sessions from "@/shots/sessions.webp";
import terminals from "@/shots/terminals.webp";

const POINTS = [
  {
    title: "A ping when a turn ends",
    text: "Desktop notifications carry the last message from Claude Code or Codex. Slack and email are optional.",
  },
  {
    title: "Every past session, searchable",
    text: "Search the Claude Code and Codex conversations on your computer and resume one in a new tab.",
  },
  {
    title: "Back after a restart",
    text: "Terminals that were running Claude Code or Codex reopen the same conversation.",
  },
  {
    title: "Usage limits in view",
    text: "Your Claude and Codex limits and reset times sit in the status bar.",
  },
];

const KEYS = ["Ctrl+Shift+A", "Split panes", "Scrollback survives tab switches", "Opens in its own window"];

export function Agents() {
  return (
    <>
      <Section id="agents">
        <div className="grid items-center gap-12 lg:grid-cols-[5fr_7fr] lg:gap-16">
          <div>
            <SectionHead label="AI agents" title="Know which agent is still thinking.">
              Run Claude Code, Codex or OpenCode in as many terminals as you like. Gitpervisor marks
              each project as working or done, so you stop checking on a terminal that finished ten
              minutes ago.
            </SectionHead>
            <ul className="mt-8 space-y-5">
              {POINTS.map((p) => (
                <li key={p.title} className="border-l-2 border-line-2 pl-4">
                  <h3 className="font-medium text-ink">{p.title}</h3>
                  <p className="mt-1 text-[15px] leading-relaxed text-muted">{p.text}</p>
                </li>
              ))}
            </ul>
          </div>
          <Shot
            src={sessions}
            sizes="(min-width: 1024px) 700px, 100vw"
            alt="Session history listing five past Claude Code sessions for one project, each with a summary and a button to resume it."
          />
        </div>
      </Section>

      <Section raised>
        <div className="flex flex-col gap-8 lg:flex-row lg:items-end lg:justify-between">
          <SectionHead label="Terminals" title="One wall for every terminal you have open.">
            Press Ctrl+Shift+A and the terminals of all your projects tile onto one screen. They are
            real shells, so your prompt, vim and full-screen tools work as usual.
          </SectionHead>
          <ul className="flex max-w-sm flex-wrap gap-2 lg:justify-end">
            {KEYS.map((k) => (
              <li key={k} className="rounded-md border border-line bg-card px-3 py-1.5 font-mono text-xs text-muted">
                {k}
              </li>
            ))}
          </ul>
        </div>
        <div className="mt-12">
          <Shot
            src={terminals}
            alt="Three terminals side by side. Agents are fixing a slow checkout, repairing cart tests and splitting a cache by region."
            className="h-[300px] w-full max-w-none object-cover object-left-top sm:h-auto"
          />
        </div>
      </Section>
    </>
  );
}
