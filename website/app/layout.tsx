import type { Metadata } from "next";
import { Geist, Geist_Mono, Inter } from "next/font/google";
import "./globals.css";
import { SITE_URL } from "@/lib/github";

const geist = Geist({ subsets: ["latin"], variable: "--font-geist", display: "swap" });
const geistMono = Geist_Mono({ subsets: ["latin"], variable: "--font-geist-mono", display: "swap" });
const inter = Inter({ subsets: ["latin"], variable: "--font-inter", display: "swap" });

const title = "Gitpervisor: every repo, terminal and AI agent in one window";
const description =
  "See the state of all your Git projects, work in real terminals, and know which Claude Code or Codex session is still running. Free, MIT-licensed desktop app for Windows, macOS and Linux.";

export const metadata: Metadata = {
  metadataBase: new URL(SITE_URL),
  title,
  description,
  applicationName: "Gitpervisor",
  keywords: [
    "git",
    "terminal multiplexer",
    "AI coding agent",
    "Claude Code",
    "Codex",
    "remote desktop",
    "SSH client",
    "video editor",
    "PDF editor",
    "developer tools",
    "open source",
    "Tauri",
    "desktop app",
  ],
  authors: [{ name: "Gitpervisor" }],
  openGraph: {
    type: "website",
    url: SITE_URL,
    title,
    description,
    siteName: "Gitpervisor",
    images: [{ url: "/og.png", width: 1200, height: 630, alt: title }],
  },
  twitter: {
    card: "summary_large_image",
    title,
    description,
    images: ["/og.png"],
  },
  icons: { icon: "/favicon.ico" },
};

export default function RootLayout({
  children,
}: Readonly<{ children: React.ReactNode }>) {
  return (
    <html
      lang="en"
      className={`${inter.variable} ${geist.variable} ${geistMono.variable}`}
    >
      <body className="min-h-dvh bg-base font-sans text-ink antialiased">
        {children}
      </body>
    </html>
  );
}
