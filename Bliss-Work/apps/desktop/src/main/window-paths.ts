import { join } from "node:path";
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));

export const DEV_URL = process.env.ELECTRON_RENDERER_URL;
export const preloadMain = join(here, "../preload/index.js");
export const preloadSticky = join(here, "../preload/sticky.js");
export const rendererDir = join(here, "../renderer");
