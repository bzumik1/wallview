export const FONT_FAMILY = "WallView Inter";

export const registerFont = (moduleUrl: string): void => {
  if (typeof FontFace === "undefined" || !document.fonts) return;
  for (const face of document.fonts) if (face.family.replace(/"/g, "") === FONT_FAMILY) return;
  const face = new FontFace(FONT_FAMILY, `url("${new URL("inter.woff2", moduleUrl).href}") format("woff2")`, { weight: "100 900", display: "block" });
  document.fonts.add(face);
};
