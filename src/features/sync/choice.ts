import { createStore } from '@/services/store';
import { ALL_FIELDS, type RefreshChoice } from './syncModel';

/**
 * The titles picked in the Refresh Metadata dialog. Kept outside the Updates tab so the choice
 * survives a visit to another tab; it is not saved, because a one-off choice has no business
 * outliving the window.
 */
export const refreshChoice = createStore<RefreshChoice>({ mediaIds: [], fields: ALL_FIELDS });
