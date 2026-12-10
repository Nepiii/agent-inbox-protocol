// ESM resolve hook registered by forbid-sharp.mjs: the name asked for, then the file it
// resolved to, before anything of it is loaded (forbid-identity.mjs).
import { forbiddenRequest, forbiddenTarget, refusal } from './forbid-identity.mjs';

export async function resolve(specifier, context, next) {
  if (forbiddenRequest(specifier)) throw refusal(specifier);
  const resolved = await next(specifier, context);
  const pkg = forbiddenTarget(resolved.url);
  if (pkg) throw refusal(specifier, pkg);
  return resolved;
}
