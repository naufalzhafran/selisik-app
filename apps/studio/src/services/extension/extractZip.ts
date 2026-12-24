import extract from "extract-zip";

const FILE_TYPE_MASK = 0o170000;
const SYMLINK_TYPE = 0o120000;

/**
 * Extracts a zip archive into `dir`, an absolute path.
 *
 * Archives that contain symlinks are rejected: extract-zip creates them
 * without checking where they point, so a crafted archive could write or read
 * outside of `dir`. Plugins and themes don't need them.
 */
export async function extractZip(archivePath: string, dir: string): Promise<void> {
  await extract(archivePath, {
    dir,
    onEntry(entry) {
      const mode = (entry.externalFileAttributes >> 16) & 0xffff;
      if ((mode & FILE_TYPE_MASK) === SYMLINK_TYPE) {
        throw new Error(`Archive contains a symlink: ${entry.fileName}`);
      }
    },
  });
}
