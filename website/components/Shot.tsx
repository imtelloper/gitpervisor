import Image, { type StaticImageData } from "next/image";

/** A real app screenshot. `className` sizes the image, e.g. to crop it on phones. */
export function Shot({
  src,
  alt,
  sizes = "(min-width: 1248px) 1200px, 100vw",
  preload = false,
  className = "h-auto w-full",
  frameClassName = "rounded-xl border border-line shadow-2xl shadow-black/50",
}: {
  src: StaticImageData;
  alt: string;
  sizes?: string;
  preload?: boolean;
  className?: string;
  frameClassName?: string;
}) {
  return (
    <div className={`overflow-hidden bg-panel ${frameClassName}`}>
      <Image src={src} alt={alt} sizes={sizes} quality={85} preload={preload} className={className} />
    </div>
  );
}
