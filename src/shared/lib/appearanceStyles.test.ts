// @vitest-environment happy-dom
import glassStyles from "../../styles/glass.css?inline";
import capsuleStyles from "../../capsule/capsule.css?inline";
import type { Window } from "happy-dom";
import { afterEach, expect, it } from "vitest";
import { applyAccent, ACCENTS } from "./accent";
import { applyEffectiveTheme } from "./appearance";

const root = document.documentElement;
const device = (window as unknown as Window).happyDOM.settings.device;
const initialScheme = device.prefersColorScheme;

afterEach(() => {
  document.head.replaceChildren();
  document.body.replaceChildren();
  delete root.dataset.theme;
  root.removeAttribute("style");
  device.prefersColorScheme = initialScheme;
});

const loadStyles = (css: string) => {
  document.head.appendChild(document.createElement("style")).textContent = css;
};

const addElement = (classes: string, parent = document.body) => {
  const element = document.createElement("div");
  element.className = classes;
  parent.appendChild(element);
  return element;
};

it.each([["glass.css", glassStyles], ["capsule.css", capsuleStyles]])(
  "uses the native dark scheme before the script sets an explicit theme in %s",
  (_, css) => {
    loadStyles(css);
    device.prefersColorScheme = "dark";
    expect(getComputedStyle(root).colorScheme).toBe("dark");
    root.dataset.theme = "light";
    expect(getComputedStyle(root).colorScheme).toBe("light");
  },
);

it("recolors release surfaces and shared controls when the window appearance changes", () => {
  loadStyles(glassStyles);
  const pause = addElement("recording-pause-banner");
  const shortcut = addElement("card-shortcut");
  const queueNext = addElement("queue-next");
  const favoriteSearch = addElement("favorite-search");
  const favoriteActions = addElement("favorite-actions");
  const storageAndIgnoredApps = addElement("setting-details");
  const pickedAppearance = addElement("segment is-active");
  const appPicker = addElement("modal-panel-app-selector");
  const toast = addElement("toast glass-popover");
  const permission = addElement("permission-icon");

  applyAccent("purple");
  const colors = () => [
    getComputedStyle(pause).color,
    getComputedStyle(shortcut).color,
    getComputedStyle(queueNext).color,
    getComputedStyle(favoriteSearch).backgroundColor,
    getComputedStyle(favoriteActions).backgroundColor,
    getComputedStyle(storageAndIgnoredApps).borderTopColor,
    getComputedStyle(pickedAppearance).backgroundColor,
    getComputedStyle(appPicker).backgroundColor,
    getComputedStyle(toast).backgroundColor,
    getComputedStyle(permission).color,
  ];
  applyEffectiveTheme("light");
  const light = colors();
  applyEffectiveTheme("dark");
  const dark = colors();
  for (const [index, color] of dark.entries()) {
    expect(color).toBeTruthy();
    expect(color).not.toBe(light[index]);
  }
  expect(getComputedStyle(queueNext).color).toBe(ACCENTS.purple.darkInk);
  applyEffectiveTheme("light");
  expect(colors()).toEqual(light);
});

it("uses the matching theme colors for the close button and update notices", () => {
  loadStyles(glassStyles);
  const close = addElement("window-close");
  const dot = addElement("settings-update-dot", addElement("settings-button"));
  const banner = addElement("update-banner");
  const bannerLink = addElement("link-button", banner);
  const dialog = addElement("modal-panel glass-popover update-dialog");
  const notes = addElement("update-notes", dialog);
  const reminder = addElement("update-install-reminder", dialog);
  applyAccent("purple");

  const surfaces = () => [
    getComputedStyle(close).color,
    getComputedStyle(close).backgroundColor,
    getComputedStyle(banner).color,
    getComputedStyle(banner).backgroundColor,
    getComputedStyle(dialog).backgroundColor,
    getComputedStyle(notes).color,
    getComputedStyle(reminder).backgroundColor,
  ];
  applyEffectiveTheme("light");
  const light = surfaces();
  expect(getComputedStyle(dot).backgroundColor).toBe(ACCENTS.purple.base);
  expect(getComputedStyle(bannerLink).color).toBe(ACCENTS.purple.strong);

  applyEffectiveTheme("dark");
  surfaces().forEach((color, index) => {
    expect(color).toBeTruthy();
    expect(color).not.toBe(light[index]);
  });
  expect(getComputedStyle(dot).backgroundColor).toBe(ACCENTS.purple.darkInk);
  expect(getComputedStyle(bannerLink).color).toBe(ACCENTS.purple.darkInk);
});

it("changes glass capsule ink while both black styles keep the same colors", () => {
  loadStyles(capsuleStyles);
  applyAccent("green");
  const glass = addElement("capsule is-glass");
  const glassBadge = addElement("capsule-count", glass);
  // Both black capsule styles use the same front-end class.
  const black = addElement("capsule is-island");
  const blackBadge = addElement("capsule-count", black);
  const blackColors = () => [getComputedStyle(black).color, getComputedStyle(blackBadge).color];

  applyEffectiveTheme("light");
  const lightBlackColors = blackColors();
  const lightGlassInk = getComputedStyle(glass).color;
  expect(getComputedStyle(glassBadge).color).toBe(ACCENTS.green.strong);
  applyEffectiveTheme("dark");
  expect(getComputedStyle(glass).color).not.toBe(lightGlassInk);
  expect(getComputedStyle(glassBadge).color).toBe(ACCENTS.green.darkInk);
  expect(blackColors()).toEqual(lightBlackColors);
});
