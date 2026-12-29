import { useCallback } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { api } from '@/services/api';
import { keys } from '@/hooks/queries';
import type { AppInfo } from '@/types/api';

/**
 * Marks first-run setup as done. The cached app info is updated at once, so the route
 * guard lets the user through before the refetch has come back.
 */
export function useCompleteOnboarding() {
  const qc = useQueryClient();
  return useCallback(async () => {
    await api.completeOnboarding();
    qc.setQueryData<AppInfo>(keys.appInfo, (old) => (old ? { ...old, onboarded: true } : old));
    void qc.invalidateQueries({ queryKey: keys.appInfo });
  }, [qc]);
}
