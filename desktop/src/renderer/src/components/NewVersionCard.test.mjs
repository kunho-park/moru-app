import { afterAll, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";

const originalWindow = globalThis.window;
Object.defineProperty(globalThis, "window", {
  configurable: true,
  value: { moru: { openExternal: async () => undefined } },
});

const { MORU2_DOWNLOAD_URL, NewVersionCard } = await import(
  "./NewVersionCard.tsx?new-version-card-test"
);

afterAll(() => {
  if (originalWindow === undefined) {
    delete globalThis.window;
  } else {
    Object.defineProperty(globalThis, "window", {
      configurable: true,
      value: originalWindow,
    });
  }
});

function common(language) {
  const path = new URL(`../i18n/${language}/common.json`, import.meta.url);
  return JSON.parse(readFileSync(path, "utf8"));
}

async function render(language) {
  const i18n = createInstance();
  await i18n.init({
    lng: language,
    interpolation: { escapeValue: false },
    resources: { [language]: { translation: { common: common(language) } } },
  });
  return renderToStaticMarkup(
    createElement(I18nextProvider, { i18n }, createElement(NewVersionCard)),
  );
}

test("the card points to the moru 2 download page", () => {
  expect(MORU2_DOWNLOAD_URL).toBe("https://moru.gg/ko/download-app");
});

test("the card shows at launch in every app language", async () => {
  const ko = await render("ko");
  expect(ko).toContain("새 번역기 moru 2가 나왔어요");
  expect(ko).toContain("다운로드");
  expect(ko).toContain("나중에");

  const en = await render("en");
  expect(en).toContain("The new translator, moru 2, is out");
  expect(en).toContain("Download");
  expect(en).toContain("Later");
});
