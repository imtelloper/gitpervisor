import { MonitorSmartphone, SquareTerminal } from "lucide-react";

import { Section, SectionHead } from "@/components/Section";

const CARDS = [
  {
    icon: MonitorSmartphone,
    title: "Remote desktop",
    text: "See and control another PC that runs Gitpervisor. Windows, macOS and Linux can sit on either end.",
    points: [
      "Only devices you register can ask to connect, and you approve each request unless you choose otherwise.",
      "End-to-end encrypted. PCs connect directly when they can and through a relay when they can't.",
      "On Windows hosts, admin windows, UAC prompts and the lock screen stay under control.",
      "Copy text both ways, send files, and switch between monitors.",
    ],
  },
  {
    icon: SquareTerminal,
    title: "SSH",
    text: "Save your servers once and open them in a built-in terminal, beside your local ones.",
    points: [
      "Import hosts from ~/.ssh/config.",
      "Keys, agents, passwords and two-factor prompts all work.",
      "Passwords can be kept in your system keychain, and host keys are checked against known_hosts.",
      "Move files with a two-pane SFTP window.",
    ],
  },
];

export function Remote() {
  return (
    <Section id="remote">
      <SectionHead label="Remote" title="Reach your other machines.">
        Left an agent running on the PC at home? Open its screen, or a shell on the server, without
        installing another app.
      </SectionHead>
      <div className="mt-12 grid gap-5 lg:grid-cols-2">
        {CARDS.map(({ icon: Icon, title, text, points }) => (
          <div key={title} className="rounded-2xl border border-line bg-card p-7 sm:p-9">
            <Icon className="h-7 w-7 text-accent" strokeWidth={1.5} aria-hidden />
            <h3 className="mt-5 font-display text-2xl font-semibold tracking-tight text-ink">{title}</h3>
            <p className="mt-3 text-pretty leading-relaxed text-ink/90">{text}</p>
            <ul className="mt-6 divide-y divide-line border-t border-line">
              {points.map((p) => (
                <li key={p} className="py-3.5 text-[15px] leading-relaxed text-muted">
                  {p}
                </li>
              ))}
            </ul>
          </div>
        ))}
      </div>
    </Section>
  );
}
