import type { LaunchStore } from './launch';

export const INTRO_SEEN_KEY = 'moru.introSeen';

/** Browser shell: `introSeen` in localStorage. A storage that refuses (quota, privacy mode) means a full intro next time. */
export function webStorageLaunchStore(storage: Pick<Storage, 'getItem' | 'setItem'>): LaunchStore {
  return {
    async readIntroSeen() {
      try {
        return storage.getItem(INTRO_SEEN_KEY) === '1';
      } catch {
        return false;
      }
    },
    async writeIntroSeen() {
      try {
        storage.setItem(INTRO_SEEN_KEY, '1');
      } catch {
        // nothing to keep it in; the next launch plays the full intro again
      }
    },
  };
}
