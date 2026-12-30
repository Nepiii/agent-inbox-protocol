// The packages the site's build must never run, and how a module is recognised as one of
// them: by the name asked for, and by what that name resolved to on disk. Shared by the
// CommonJS check in forbid-sharp.mjs and the ESM hook in forbid-sharp-hooks.mjs.
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, join, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAMES = ['sharp', 'svgo', 'css-select', 'css-what', 'domutils'];

/** A package name the build must not run: those five, and every @img/sharp* package. */
export const forbiddenName = name =>
  typeof name === 'string' && (NAMES.includes(name) || name.startsWith('@img/sharp'));

/** A bare request for one of them, or for a file inside one ("css-what/package.json"). */
export const forbiddenRequest = request => {
  if (typeof request !== 'string' || request.startsWith('.') || request.startsWith('/')) return false;
  const parts = request.split('/');
  return forbiddenName(request.startsWith('@') ? parts.slice(0, 2).join('/') : parts[0]);
};

// The package each folder under node_modules is, after links are followed.
function folderNames(real) {
  const parts = real.split(sep);
  const names = [];
  parts.forEach((part, i) => {
    if (part !== 'node_modules' || i + 1 >= parts.length) return;
    names.push(parts[i + 1].startsWith('@') ? `${parts[i + 1]}/${parts[i + 2]}` : parts[i + 1]);
  });
  return names;
}

const declared = new Map(); // folder -> the name in its nearest package.json that has one
function nearestPackageName(dir) {
  if (declared.has(dir)) return declared.get(dir);
  let name = null;
  const file = join(dir, 'package.json');
  if (existsSync(file)) {
    try {
      const value = JSON.parse(readFileSync(file, 'utf8')).name;
      if (typeof value === 'string') name = value;
    } catch {
      name = null; // an unreadable manifest names nothing; the folder names still apply
    }
  }
  if (name === null && dirname(dir) !== dir) name = nearestPackageName(dirname(dir));
  declared.set(dir, name);
  return name;
}

/**
 * The forbidden package a resolved module belongs to, or null. `target` is a file path or
 * a file: URL; built-in modules (node:fs) and other URL schemes are not files, and pass.
 * The file's real path is used, so a link or an alias under another name is seen through:
 * any node_modules folder on that path, and the nearest package.json's name, count.
 */
export function forbiddenTarget(target) {
  let path = target;
  if (typeof target === 'string' && target.startsWith('file:')) path = fileURLToPath(target);
  if (typeof path !== 'string' || !path.startsWith('/')) return null;
  let real;
  try {
    real = realpathSync(path);
  } catch {
    real = path;
  }
  const names = [...folderNames(real), nearestPackageName(dirname(real))];
  return names.find(forbiddenName) || null;
}

export const refusal = (request, pkg) =>
  new Error(`forbid-sharp: the build tried to load "${request}"`
    + (pkg && pkg !== request ? `, which is ${pkg}` : '') + '; this site must not run it');
