/**
 * moru 2 replaces this app. At every launch a card points to its download
 * page; the rest of the app keeps working, and "Later" hides the card until
 * the next launch.
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

// Relative imports keep this module loadable under `bun test` (the `@/`
// alias lives in the vite config, not in bun's resolver).
import { moru } from "../lib/bridge";

export const MORU2_DOWNLOAD_URL = "https://moru.gg/ko/download-app";

export function NewVersionCard() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(true);
  if (!open) return null;

  return (
    <aside
      aria-labelledby="moru2-title"
      className="fixed right-4 bottom-4 z-50 flex w-72 animate-fade-in-up flex-col gap-3 border border-edge bg-raised p-4"
    >
      <div id="moru2-title" className="text-[13px] font-bold text-text">
        {t("common.moru2.title")}
      </div>
      <div className="flex justify-end gap-2">
        <button
          onClick={() => setOpen(false)}
          className="px-3 py-1.5 text-[12px] text-text2 hover:bg-hover hover:text-text"
        >
          {t("common.moru2.later")}
        </button>
        <button
          onClick={() => {
            void moru.openExternal(MORU2_DOWNLOAD_URL);
            setOpen(false);
          }}
          className="bg-accent px-3 py-1.5 text-[12px] font-bold text-sel-ink hover:bg-accent-hi"
        >
          {t("common.moru2.download")}
        </button>
      </div>
    </aside>
  );
}
