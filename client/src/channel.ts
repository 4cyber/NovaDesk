/**
 * Release channel (see src-tauri/src/channel.rs): the beta built from the `beta`
 * branch installs next to the stable app as "NovaDesk Beta", with its host on its
 * own port. `VITE_NOVADESK_CHANNEL=beta` at build time (.github/workflows/beta.yml).
 */
export const BETA = import.meta.env.VITE_NOVADESK_CHANNEL === 'beta';
/** Port of this app's own host, where it reads its address and password. */
export const LOCAL_PORT = BETA ? 7870 : 7860;
