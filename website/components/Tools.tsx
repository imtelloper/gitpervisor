import type { StaticImageData } from "next/image";

import { Section, SectionHead } from "@/components/Section";
import { Shot } from "@/components/Shot";
import api from "@/shots/api.webp";
import database from "@/shots/database.webp";
import report from "@/shots/report.webp";

const FLUSH = "rounded-tl-xl border-l border-t border-line";

function ShotCard({
  title,
  text,
  src,
  alt,
  className,
  sizes = "(min-width: 1024px) 700px, 640px",
}: {
  title: string;
  text: string;
  src: StaticImageData;
  alt: string;
  className: string;
  sizes?: string;
}) {
  return (
    <div className="flex flex-col overflow-hidden rounded-2xl border border-line bg-card pl-7 pt-7 sm:pl-8 sm:pt-8">
      <h3 className="pr-7 font-display text-xl font-semibold tracking-tight text-ink">{title}</h3>
      <p className="mb-8 mt-2 max-w-2xl pr-7 text-[15px] leading-relaxed text-muted">{text}</p>
      <div className="mt-auto">
        <Shot src={src} alt={alt} sizes={sizes} frameClassName={FLUSH} className={className} />
      </div>
    </div>
  );
}

const MORE = [
  { title: "Code editor", text: "Language servers for 11 language families, quick open, and find in files." },
  { title: "Built-in browser", text: "Preview localhost or keep the docs open in a tab beside your terminal." },
  { title: "Design tool", text: "Figvisor, a modified build of the open-source FigCraft, for screens, prototypes and vectors." },
  { title: "Schema diagrams", text: "Draw an ER diagram or generate one from a live database, then export the SQL." },
  { title: "Images and video", text: "Edit images in layers, trim video, and caption it on your own machine. Video tools use FFmpeg, a separate download." },
  { title: "PDF and Office files", text: "Annotate PDFs, rearrange their pages, and open Word, Excel and PowerPoint files." },
  { title: "Notes and to-dos", text: "Markdown notes for each project, a daily to-do list, and note links your agents can read." },
  { title: "Resource monitor", text: "Processor, GPU, memory and disk use for every process, plus a map of what fills your drive." },
];

export function Tools() {
  return (
    <Section id="tools" raised>
      <SectionHead center label="Tools" title="The tools you keep switching to, already inside.">
        A database client, an API client, a browser, file viewers and a work report, all next to the
        project they belong to.
      </SectionHead>

      <div className="mt-14 grid gap-5 lg:grid-cols-2">
        <ShotCard
          title="Database workspace"
          text="MongoDB, PostgreSQL, MySQL, SQL Server, SQLite and Redis in one place. Mark a connection read-only and the app refuses to run writes."
          src={database}
          alt="SQL query over customers and orders with twelve result rows, and the table list on the left."
          className="h-[260px] w-full max-w-none object-cover object-left-top sm:h-[340px]"
        />
        <ShotCard
          title="API client"
          text="Collections, environments and auth. The app sends the request itself, so browser CORS rules don't apply."
          src={api}
          alt="A GET request to a local orders endpoint with three parameters and the JSON response."
          className="h-[260px] w-full max-w-none object-cover object-left-top sm:h-[340px]"
        />
        <div className="lg:col-span-2">
          <ShotCard
            title="Work report"
            text="A year of commits and AI prompts on one heatmap. Get day, week and month summaries from a model on your computer, or from a server you set up."
            src={report}
            alt="Contribution heatmap for three projects from January to December."
            sizes="(min-width: 1248px) 1200px, (min-width: 640px) 100vw, 970px"
            className="h-[200px] w-full max-w-none object-cover object-left-top sm:h-auto"
          />
        </div>
      </div>

      <dl className="mt-14 grid gap-x-12 sm:grid-cols-2 lg:grid-cols-4 lg:gap-x-10">
        {MORE.map((m) => (
          <div key={m.title} className="border-t border-line py-6">
            <dt className="font-medium text-ink">{m.title}</dt>
            <dd className="mt-2 text-[15px] leading-relaxed text-muted">{m.text}</dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}
