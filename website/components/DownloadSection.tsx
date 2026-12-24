import NextLink from "next/link";

import { DownloadCards } from "@/components/DownloadButtons";
import { Section } from "@/components/Section";
import type { ReleaseInfo } from "@/lib/github";

export function DownloadSection({ release }: { release: ReleaseInfo | null }) {
  return (
    <Section id="download">
      <div className="mb-14 max-w-2xl">
        <h2 className="text-balance font-display text-4xl font-semibold leading-[1.1] tracking-tight text-ink sm:text-5xl">
          Get Gitpervisor{release ? ` ${release.version.replace(/^v/, "")}` : ""}
        </h2>
        <p className="mt-5 text-pretty text-lg leading-relaxed text-muted">
          Free and MIT-licensed, with no account and no telemetry. The app checks for new versions and
          verifies their signature before it installs them. See{" "}
          <NextLink
            href="/code-signing-policy#privacy"
            className="rounded text-ink underline decoration-line-2 underline-offset-4 transition hover:decoration-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
          >
            what it sends over the network
          </NextLink>
          .
        </p>
      </div>
      <DownloadCards release={release} />
    </Section>
  );
}
