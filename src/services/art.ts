import { transport } from './transport';

/** The address of an artwork cache key (null when there is no artwork). */
export function artUrl(key: string | null | undefined): string | null {
  return key ? transport.artUrl(key) : null;
}
