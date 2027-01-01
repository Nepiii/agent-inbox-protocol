// Loaded before a second build by scripts/site-build.sh: the clock says a day in another year.
// The pages must come out the same, byte for byte: what is reviewed must not change with the date.
const Real = globalThis.Date;
const AHEAD = 400 * 24 * 60 * 60 * 1000;
globalThis.Date = class Date extends Real {
  constructor(...args) { if (args.length) super(...args); else super(Real.now() + AHEAD); }
  static now() { return Real.now() + AHEAD; }
};
