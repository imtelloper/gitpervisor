"use client";

import { useState } from "react";
import { Check, Copy, Download } from "lucide-react";
import { GitHubIcon } from "@/components/icons";
import {
  assetUrl,
  GITHUB_URL,
  hasAsset,
  RELEASES_URL,
  SITE_URL,
  type Platform,
  type ReleaseInfo,
} from "@/lib/github";
import {
  useDetectedPlatform,
  type DetectedArch,
  type DetectedOS,
} from "@/lib/use-os";

/* ── Brand glyphs (lucide has no OS brand icons) ───────────────────── */
function WindowsIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden>
      <path d="M0 3.449 9.75 2.1v9.451H0m10.949-9.602L24 0v11.4H10.949M0 12.6h9.75v9.451L0 20.699M10.949 12.6H24V24l-12.9-1.801" />
    </svg>
  );
}
function AppleIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden>
      <path d="M16.365 1.43c0 1.14-.493 2.27-1.177 3.08-.744.9-1.99 1.57-2.987 1.57-.12 0-.23-.02-.3-.03-.01-.06-.04-.22-.04-.39 0-1.15.572-2.27 1.206-2.98.804-.94 2.142-1.64 3.248-1.68.03.13.05.28.05.43zm4.565 15.71c-.03.07-.463 1.58-1.518 3.12-.945 1.34-1.94 2.71-3.43 2.71-1.517 0-1.9-.88-3.63-.88-1.698 0-2.302.91-3.67.91-1.377 0-2.332-1.26-3.428-2.8-1.287-1.82-2.323-4.63-2.323-7.28 0-4.28 2.797-6.55 5.552-6.55 1.448 0 2.675.95 3.6.95.865 0 2.222-1.01 3.902-1.01.613 0 2.886.06 4.374 2.19-.114.07-2.383 1.39-2.383 4.18 0 3.26 2.854 4.42 2.955 4.45z" />
    </svg>
  );
}
function LinuxIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden>
      <path d="M12 2c-2.1 0-3.5 1.8-3.5 4 0 .9.2 1.6.2 2.4 0 .8-1 2-1.8 3.5-.9 1.6-1.7 3.4-1.7 4.9 0 1.3.5 2.3 1.4 2.9-.2.5-.3 1-.3 1.4 0 .9.7 1.5 1.9 1.5.8 0 1.4-.3 1.9-.7.5.1 1.1.2 1.8.2s1.3-.1 1.8-.2c.5.4 1.1.7 1.9.7 1.2 0 1.9-.6 1.9-1.5 0-.4-.1-.9-.3-1.4.9-.6 1.4-1.6 1.4-2.9 0-1.5-.8-3.3-1.7-4.9-.8-1.5-1.8-2.7-1.8-3.5 0-.8.2-1.5.2-2.4 0-2.2-1.4-4-3.5-4zm-1.4 5.1c.4 0 .7.4.7.9s-.3.9-.7.9-.7-.4-.7-.9.3-.9.7-.9zm2.8 0c.4 0 .7.4.7.9s-.3.9-.7.9-.7-.4-.7-.9.3-.9.7-.9zm-1.4 2.3c.7 0 1.6.5 1.6.9 0 .3-.9.8-1.6.8s-1.6-.5-1.6-.8c0-.4.9-.9 1.6-.9z" />
    </svg>
  );
}

const PLATFORMS: {
  platform: Platform;
  label: string;
  ext: string;
  Icon: (p: { className?: string }) => React.ReactElement;
  /** What the file is, for the download cards. */
  detail: string;
  /** Emphasise this button when client-side detection matches the visitor. */
  matches: (os: DetectedOS, arch: DetectedArch) => boolean;
  /** Hide when the latest release ships no such asset (pre-arm64 releases). */
  optional?: boolean;
}[] = [
  {
    platform: "windows",
    label: "Windows",
    ext: ".exe",
    detail: "Installer for 64-bit Windows 10 and 11",
    Icon: WindowsIcon,
    matches: (os) => os === "windows",
  },
  {
    platform: "macos",
    label: "macOS",
    ext: ".dmg · universal",
    detail: "Universal app for Apple silicon and Intel",
    Icon: AppleIcon,
    matches: (os) => os === "macos",
  },
  {
    platform: "linux",
    label: "Linux",
    ext: ".deb · x86_64",
    detail: "Package for Ubuntu and Debian on x86_64",
    Icon: LinuxIcon,
    matches: (os, arch) => os === "linux" && arch !== "arm64",
  },
  {
    platform: "linux-arm64",
    label: "Linux ARM64",
    ext: ".deb · arm64",
    detail: "Package for Ubuntu and Debian on ARM64",
    Icon: LinuxIcon,
    matches: (os, arch) => os === "linux" && arch === "arm64",
    optional: true,
  },
];

type Target = (typeof PLATFORMS)[number];

/**
 * Which buttons to render, and which one to emphasise. Optional targets are
 * dropped when the fetched release has no matching asset; when the release
 * fetch failed entirely (`null`) everything is shown, since every button then
 * falls back to the releases index anyway.
 */
function useDownloadTargets(release: ReleaseInfo | null): {
  visible: Target[];
  primary: Target;
} {
  const { os, arch } = useDetectedPlatform();
  const visible = PLATFORMS.filter(
    (p) => !p.optional || !release || hasAsset(release, p.platform),
  );
  const primary =
    visible.find((p) => p.matches(os, arch)) ??
    // ARM visitor, but this release has no ARM build → offer the x86_64 one.
    (os === "linux" ? visible.find((p) => p.platform === "linux") : undefined) ??
    // Detection unresolved (SSR / first paint) → Windows, matching the design.
    visible[0];

  return { visible, primary };
}

/* ── macOS terminal install ─────────────────────────────────────────────
 * Release builds aren't Apple-notarized, so a browser-downloaded .dmg is
 * quarantined and Gatekeeper blocks the first launch. curl doesn't set the
 * quarantine flag, so public/install.sh gives a plain double-click install. */
const MAC_INSTALL_COMMAND = `curl -fsSL ${SITE_URL}/install.sh | bash`;

function MacInstallCommand() {
  const [copied, setCopied] = useState(false);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(MAC_INSTALL_COMMAND);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      /* clipboard blocked — the command text stays selectable */
    }
  };

  return (
    <div className="flex w-full max-w-2xl flex-col gap-3">
      <div className="flex w-full items-center gap-2 rounded-xl border border-line bg-panel py-1.5 pl-4 pr-1.5 text-left">
        <code className="w-0 min-w-0 flex-1 overflow-x-auto whitespace-nowrap font-mono text-[13px] text-ink">
          <span className="select-none text-faint">$ </span>
          {MAC_INSTALL_COMMAND}
        </code>
        <button
          type="button"
          onClick={copy}
          aria-label="Copy install command"
          className="inline-flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs text-muted transition hover:bg-card-2 hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          {copied ? (
            <Check className="h-3.5 w-3.5 text-green" />
          ) : (
            <Copy className="h-3.5 w-3.5" />
          )}
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <p className="text-left text-sm leading-relaxed text-muted">
        Paste into Terminal to install with no Gatekeeper warning. Using the
        .dmg instead? macOS blocks its first launch — open{" "}
        <span className="text-ink">System Settings › Privacy &amp; Security</span>{" "}
        and click <span className="text-ink">Open Anyway</span>.
      </p>
    </div>
  );
}

const FOCUS =
  "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:ring-offset-base";

/* ── Hero: one button for the detected OS, the rest as links ───────── */
export function HeroDownload({ release }: { release: ReleaseInfo | null }) {
  const { visible, primary } = useDownloadTargets(release);

  return (
    <div className="flex flex-col items-center gap-5">
      <div className="flex flex-wrap items-center justify-center gap-3">
        <a
          href={assetUrl(release, primary.platform)}
          className={`inline-flex min-h-12 items-center gap-3 rounded-xl bg-accent px-6 text-base font-medium text-ink-invert transition hover:brightness-110 ${FOCUS}`}
        >
          <primary.Icon className="h-5 w-5 shrink-0" />
          Download for {primary.label}
        </a>
        <a
          href={GITHUB_URL}
          target="_blank"
          rel="noopener noreferrer"
          className={`inline-flex min-h-12 items-center gap-2.5 rounded-xl border border-line-2 px-6 text-base font-medium text-ink transition hover:bg-card ${FOCUS}`}
        >
          <GitHubIcon className="h-5 w-5" />
          View source
        </a>
      </div>

      {primary.platform === "macos" && <MacInstallCommand />}

      <p className="text-sm text-muted">
        {release ? `${release.version} for ` : "Also for "}
        {visible
          .filter((p) => p.platform !== primary.platform)
          .map(({ platform, label }, i) => (
            <span key={platform}>
              {i > 0 && ", "}
              <a
                href={assetUrl(release, platform)}
                className={`rounded text-ink underline decoration-line-2 underline-offset-4 transition hover:decoration-accent ${FOCUS}`}
              >
                {label}
              </a>
            </span>
          ))}
      </p>
    </div>
  );
}

/* ── Download section: one card per build ──────────────────────────── */
export function DownloadCards({ release }: { release: ReleaseInfo | null }) {
  const { visible, primary } = useDownloadTargets(release);

  return (
    <>
      <ul className={`grid gap-4 sm:grid-cols-2 ${visible.length > 3 ? "lg:grid-cols-4" : "lg:grid-cols-3"}`}>
        {visible.map(({ platform, label, detail, Icon }) => {
          const isPrimary = platform === primary.platform;
          const size = release?.downloads[platform]?.size;
          return (
            <li
              key={platform}
              className={`flex flex-col rounded-2xl border p-6 ${isPrimary ? "border-accent/60 bg-accent/[0.07]" : "border-line bg-card"}`}
            >
              <Icon className="h-7 w-7 text-ink" />
              <h3 className="mt-5 font-display text-xl font-semibold tracking-tight text-ink">{label}</h3>
              <p className="mb-6 mt-1.5 text-sm leading-relaxed text-muted">{detail}</p>
              <a
                href={assetUrl(release, platform)}
                aria-label={`Download Gitpervisor for ${label}`}
                className={`mt-auto inline-flex min-h-11 items-center justify-center gap-2 rounded-lg px-4 text-sm font-medium transition ${FOCUS} ${
                  isPrimary ? "bg-accent text-ink-invert hover:brightness-110" : "bg-line text-ink hover:bg-line-2"
                }`}
              >
                <Download className="h-4 w-4" aria-hidden />
                Download
                {size ? <span className="font-normal opacity-75">{Math.round(size / 1e6)} MB</span> : null}
              </a>
            </li>
          );
        })}
      </ul>

      <div className="mt-10 grid gap-10 lg:grid-cols-2 lg:gap-16">
        <div>
          <h3 className="mb-4 font-medium text-ink">Install on a Mac from Terminal</h3>
          <MacInstallCommand />
        </div>
        <div className="text-[15px] leading-relaxed text-muted">
          <h3 className="mb-4 font-medium text-ink">Before you install</h3>
          <p>
            Gitpervisor uses the git on your system, version 2.35 or newer. The Windows installer
            isn&apos;t code-signed yet, so SmartScreen may stop it: choose{" "}
            <span className="text-ink">More info</span>, then <span className="text-ink">Run anyway</span>.
          </p>
          <p className="mt-3">
            AppImage and .rpm builds are on the{" "}
            <a
              href={RELEASES_URL}
              className={`rounded text-ink underline decoration-line-2 underline-offset-4 transition hover:decoration-accent ${FOCUS}`}
            >
              releases page
            </a>
            .
          </p>
        </div>
      </div>
    </>
  );
}
