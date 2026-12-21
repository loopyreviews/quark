// Where things are. This file sits two levels under web/, as does the bundled generator in
// docs-site/.build/, so these resolve the same from either.
import { fileURLToPath } from "node:url";

export const WEB = fileURLToPath(new URL("../../", import.meta.url));
export const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
export const SITE = fileURLToPath(new URL("../../docs-site/", import.meta.url));
