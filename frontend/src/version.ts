declare const __WALLVIEW_VERSION__: string;

export const VERSION: string = typeof __WALLVIEW_VERSION__ === "string" ? __WALLVIEW_VERSION__ : "dev";
