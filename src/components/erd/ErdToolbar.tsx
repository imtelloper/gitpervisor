import { Boxes, FileUp, Plus, Search } from "lucide-react";

import { useMessages } from "../../i18n/ui-language";

export function ErdToolbar({
  search,
  onSearchChange,
  onCreate,
  onImport,
  onManageProductLines,
}: {
  search: string;
  onSearchChange: (value: string) => void;
  onCreate: () => void;
  onImport: () => void;
  onManageProductLines: () => void;
}) {
  const t = useMessages().erd.toolbar;
  const secondary =
    "inline-flex items-center gap-1.5 rounded border border-edge bg-panel px-3 py-1.5 text-[13px] font-medium hover:border-accent hover:text-accent";
  return (
    <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-xl font-bold">{t.title}</h1>
        <p className="mt-0.5 text-[13px] text-fg-dim">{t.subtitle}</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative">
          <Search size={15} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-fg-dim" />
          <input
            type="search"
            value={search}
            onChange={(e) => onSearchChange(e.target.value)}
            placeholder={t.searchPlaceholder}
            aria-label={t.searchAria}
            className="w-60 rounded border border-edge bg-raised py-1.5 pl-8 pr-3 text-[13px] outline-none focus:border-accent"
          />
        </div>
        <button onClick={onManageProductLines} className={secondary}>
          <Boxes size={15} />
          {t.manageProductLines}
        </button>
        <button onClick={onImport} className={secondary}>
          <FileUp size={15} />
          {t.import}
        </button>
        <button
          onClick={onCreate}
          className="inline-flex items-center gap-1.5 rounded bg-accent px-3 py-1.5 text-[13px] font-semibold text-on-accent hover:bg-accent-hover"
        >
          <Plus size={15} />
          {t.create}
        </button>
      </div>
    </div>
  );
}
