import { native } from "anvix/internal";

/** Compare SemVer precedence, ignoring build metadata. */
export const compare = native.compare;
/** Match a Cargo version requirement. */
export const satisfies = native.satisfies;
