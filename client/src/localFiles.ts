/** This computer's disk in the desktop app (commands of src-tauri/src/localfs.rs). */
import { invoke } from '@tauri-apps/api/core';
import type { DownloadSink, FsListing, UploadSource } from './transfers';

export const localList = (path: string | null) => invoke<FsListing>('local_list', { path });

export const localMkdir = (path: string) => invoke<void>('local_mkdir', { path });

/** Picked paths (files or folders) of this computer, ready to be sent. */
export async function localSource(paths: string[]): Promise<UploadSource> {
  const r = await invoke<{ files: { rel: string; path: string; size: number }[]; dirs: string[] }>('local_collect', { paths });
  return {
    dirs: r.dirs,
    files: r.files.map(f => ({
      rel: f.rel,
      size: f.size,
      read: async (offset, length) => new Uint8Array(await invoke<ArrayBuffer>('local_read', { path: f.path, offset, length })),
    })),
  };
}

/** Writes received files into `dir` of this computer. */
export function localSink(dir: string): DownloadSink {
  let token = 0;
  return {
    mkdirs: dirs => invoke('local_mkdirs', { dir, rels: dirs }),
    begin: async (rel, size) => {
      token = await invoke<number>('local_write_begin', { dir, rel, size });
    },
    write: data => invoke('local_write', data, { headers: { 'x-token': String(token), 'x-len': String(data.length) } }),
    end: async (ok, sha256) => {
      await invoke('local_write_end', { token, ok, sha256: sha256 ?? null });
    },
  };
}
