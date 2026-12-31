/** What only the Android app can do: see MainActivity.kt. */
import { onBackButtonPress } from '@tauri-apps/api/app';

export const ANDROID_APP = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
  && /Android/i.test(navigator.userAgent);

/** While the remote screen is shown: display always on, system bars hidden (a swipe from
 *  the edge brings them back for a moment), black around the picture. */
export function setViewerMode(on: boolean) {
  (window as { NovaDeskAndroid?: { setViewer(on: boolean): void } }).NovaDeskAndroid?.setViewer(on);
}

/** Back button or gesture: `handler` runs instead of leaving the app, until the returned
 *  function is called. Does nothing outside the Android app. */
export function onBack(handler: () => void): () => void {
  if (!ANDROID_APP) return () => {};
  const listener = onBackButtonPress(handler);
  // Left registered, it would keep Back from closing the app
  return () => void listener.then(l => l.unregister(), () => {});
}
