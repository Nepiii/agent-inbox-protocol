// ESM resolve hook registered by forbid-sharp.mjs.
export async function resolve(specifier, context, next) {
  if (specifier === 'sharp' || specifier.startsWith('sharp/') || specifier.startsWith('@img/sharp')) {
    throw new Error(`forbid-sharp: the build tried to load "${specifier}"; this site must not run sharp`);
  }
  return next(specifier, context);
}
