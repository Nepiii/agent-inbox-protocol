// ESM resolve hook registered by forbid-sharp.mjs.
export async function resolve(specifier, context, next) {
  const svgo = ['svgo', 'css-select', 'css-what'].some(n => specifier === n || specifier.startsWith(`${n}/`));
  if (svgo || specifier === 'sharp' || specifier.startsWith('sharp/') || specifier.startsWith('@img/sharp')) {
    throw new Error(`forbid-sharp: the build tried to load "${specifier}"; this site must not run it`);
  }
  return next(specifier, context);
}
