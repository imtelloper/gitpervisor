import type { StaticImageData } from "next/image";

import { Shot } from "@/components/Shot";

const FLUSH = "rounded-tl-xl border-l border-t border-line";

/** Card with a heading, a line of text and a screenshot that bleeds off its bottom-right corner. */
export function ShotCard({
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
