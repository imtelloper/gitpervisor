/** Page section with the shared width, padding and optional raised background. */
export function Section({
  id,
  raised = false,
  children,
}: {
  id?: string;
  raised?: boolean;
  children: React.ReactNode;
}) {
  return (
    <section
      id={id}
      className={`scroll-mt-16 px-5 py-20 sm:px-6 sm:py-28 ${raised ? "border-y border-line/60 bg-base-2" : ""}`}
    >
      <div className="mx-auto max-w-[1200px]">{children}</div>
    </section>
  );
}

export function SectionHead({
  label,
  title,
  children,
  center = false,
}: {
  label: string;
  title: string;
  children: React.ReactNode;
  center?: boolean;
}) {
  return (
    <div className={center ? "mx-auto max-w-2xl text-center" : "max-w-xl"}>
      <p className="font-mono text-xs uppercase tracking-[0.12em] text-accent">{label}</p>
      <h2 className="mt-4 text-balance font-display text-4xl font-semibold leading-[1.1] tracking-tight text-ink sm:text-5xl">
        {title}
      </h2>
      <p className="mt-5 text-pretty text-base leading-relaxed text-muted sm:text-lg">{children}</p>
    </div>
  );
}
