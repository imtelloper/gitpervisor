import { Section, SectionHead } from "@/components/Section";
import { ShotCard } from "@/components/ShotCard";
import deckvisor from "@/shots/deckvisor.webp";
import filmvisor from "@/shots/filmvisor.webp";
import pdfvisor from "@/shots/pdfvisor.webp";
import sheetvisor from "@/shots/sheetvisor.webp";
import wordvisor from "@/shots/wordvisor.webp";

const HALF = "h-[230px] w-full max-w-none object-cover object-left-top sm:h-auto";
const HALF_SIZES = "(min-width: 1024px) 700px, 100vw";

/** Hidden for now: not rendered until the editors have been tried in real use. To show it, add <Editors /> after <Tools /> in app/page.tsx and a Nav link. */
export function Editors() {
  return (
    <Section id="editors">
      <SectionHead center label="Editors" title="Edit video, PDFs and Office files too.">
        Five editors come with the installer. Each opens in its own window and works on files on your
        computer, with no account.
      </SectionHead>

      <div className="mt-14 grid gap-5 lg:grid-cols-2">
        <div className="lg:col-span-2">
          <ShotCard
            title="Filmvisor: video"
            text="Cut on a multi-track timeline, grade color with live scopes, mix audio, and add titles and captions. It uses the video codecs your system provides, so the formats it opens and exports depend on your machine."
            src={filmvisor}
            alt="Filmvisor with a sunset mountain shot titled Trail Map 2, color scopes on the left, color controls on the right, and a timeline of five clips with captions and two audio tracks."
            sizes="(min-width: 1248px) 1200px, (min-width: 640px) 100vw, 480px"
            className="h-[300px] w-full max-w-none object-cover object-[56%_0] sm:h-auto"
          />
        </div>
        <ShotCard
          title="Pdfvisor: PDFs"
          text="Edit text and images, comment, fill in and sign forms, redact, and combine, split or reorder pages."
          src={pdfvisor}
          alt="Pdfvisor with a gear rental agreement open, filled-in form fields, highlighted terms and four review comments."
          sizes={HALF_SIZES}
          className={HALF}
        />
        <ShotCard
          title="Sheetvisor: spreadsheets"
          text="Formulas, charts and conditional formatting for .xlsx and .csv files."
          src={sheetvisor}
          alt="Sheetvisor with a table of monthly sales, data bars on the order counts and a column chart of net sales."
          sizes={HALF_SIZES}
          className={HALF}
        />
        <ShotCard
          title="Wordvisor: documents"
          text="Write and review .docx files with styles, tables, comments and tracked changes."
          src={wordvisor}
          alt="Wordvisor with an engineering note that has a tracked edit and a review comment in the margin."
          sizes={HALF_SIZES}
          className={HALF}
        />
        <ShotCard
          title="Deckvisor: slides"
          text="Build .pptx decks with charts, shapes and transitions, then present them full screen."
          src={deckvisor}
          alt="Deckvisor with a slide that compares response times before and after a cache change, and slide thumbnails on the left."
          sizes={HALF_SIZES}
          className={HALF}
        />
      </div>

      <p className="mx-auto mt-10 max-w-3xl text-pretty text-center text-[15px] leading-relaxed text-muted">
        Before Sheetvisor, Wordvisor or Deckvisor overwrites a file, Gitpervisor backs up the original.
        The five editors are modified builds of the open-source FilmCraft, PdfCraft, GridCraft,
        WordCraft and DeckCraft.
      </p>
    </Section>
  );
}
