import { Agents } from "@/components/Agents";
import { DownloadSection } from "@/components/DownloadSection";
import { Editors } from "@/components/Editors";
import { Footer } from "@/components/Footer";
import { GitLoop } from "@/components/GitLoop";
import { Hero } from "@/components/Hero";
import { Nav } from "@/components/Nav";
import { Remote } from "@/components/Remote";
import { Tools } from "@/components/Tools";
import { getLatestRelease } from "@/lib/github";

export const revalidate = 3600;

export default async function Home() {
  const release = await getLatestRelease();

  return (
    <>
      <a
        href="#top"
        className="sr-only focus:not-sr-only focus:fixed focus:left-4 focus:top-4 focus:z-[60] focus:rounded-md focus:border focus:border-line focus:bg-card focus:px-4 focus:py-2 focus:text-sm focus:text-ink focus:outline-none focus:ring-2 focus:ring-accent"
      >
        Skip to content
      </a>
      <Nav />
      <main id="top" tabIndex={-1} className="outline-none">
        <Hero release={release} />
        <Agents />
        <GitLoop />
        <Remote />
        <Tools />
        <Editors />
        <DownloadSection release={release} />
      </main>
      <Footer />
    </>
  );
}
