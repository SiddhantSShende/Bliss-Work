import { useEffect, useState, type ReactNode } from 'react';
import { ActivityIndicator, AppState, StyleSheet, View } from 'react-native';
import { QueryClientProvider } from '@tanstack/react-query';
import { RuntimeProvider } from '@taskboard/app/lib/runtime';
import { isSessionDead, refreshSessionDetailed } from '@taskboard/app/lib/refresh';
import { useSession } from '@taskboard/app/store/session';
import { ThemeProvider, useThemeColors } from '../theme/ThemeProvider';
import type { ThemeColors } from '../constants/theme';
import { CallProvider } from '../calls/CallProvider';
import { config, queryClient } from './appRuntime';
import { usePushRegistration } from '../hooks/usePushRegistration';
import { useChatNotificationHealth } from '../hooks/useChatNotificationHealth';
import { isDecidedNoSession, shouldRetrySessionBootstrap, sessionBootstrapRetryDelay } from './sessionBootstrapPolicy';
import { MobileFeatureControlProvider } from '../featureControl/MobileFeatureControlProvider';
import { UpdateRequiredGate } from '../featureControl/UpdateRequiredGate';
import { UpdateProvider } from '../updates/UpdateProvider';

export function AppProviders({ children }: { children: ReactNode }) {
  return (
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <RuntimeProvider config={config}>
          <SessionBootstrap>
            <MobileFeatureControlProvider>
              <CallLayer>{children}</CallLayer>
            </MobileFeatureControlProvider>
          </SessionBootstrap>
        </RuntimeProvider>
      </QueryClientProvider>
    </ThemeProvider>
  );
}

/**
 * Mirrors packages/app/src/App.tsx's own SessionBootstrap: try to restore a
 * session via the refresh token before rendering anything that reads auth
 * status. Simpler than the web version — mobile has no sibling-window peer
 * session to wait for first (bootstrapFromPeerSession is Electron-only, for
 * its separate meeting window).
 */
function SessionBootstrap({ children }: { children: ReactNode }) {
  const status = useSession((s) => s.status);
  const [ready, setReady] = useState(false);
  const colors = useThemeColors();

  useEffect(() => {
    let alive = true;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let retryAttempt = 0;
    let refreshing = false;
    let unresolved = true;
    const restore = async () => {
      if (!alive || refreshing) return;
      refreshing = true;
      try {
        const { session, outcome } = await refreshSessionDetailed(config.authBase, config.persistToken, config.getRefreshToken);
        if (!alive) return;
        setReady(true);
        if (isDecidedNoSession(session, outcome)) {
          // The server answered: nobody is signed in. Leave `loading` so the auth
          // navigator renders, and stop retrying (a retry cannot conjure a session).
          useSession.getState().clear();
          unresolved = false;
          return;
        }
        if (!shouldRetrySessionBootstrap(session, isSessionDead())) {
          unresolved = false;
          return;
        }

        retryAttempt += 1;
        retryTimer = setTimeout(() => void restore(), sessionBootstrapRetryDelay(retryAttempt));
      } finally {
        refreshing = false;
      }
    };
    const appStateSub = AppState.addEventListener('change', (next) => {
      if (next !== 'active' || !alive || !unresolved) return;
      if (retryTimer) clearTimeout(retryTimer);
      void restore();
    });
    void restore();
    return () => {
      alive = false;
      appStateSub.remove();
      if (retryTimer) clearTimeout(retryTimer);
    };
  }, []);

  if (!ready || status === 'loading') {
    return (
      <View style={createStyles(colors).loadingGate}>
        <ActivityIndicator color={colors.accent} size="large" />
      </View>
    );
  }
  return <>{children}</>;
}

const layerStyles = StyleSheet.create({
  fill: { flex: 1 },
});

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    loadingGate: { flex: 1, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.bg },
  });
}

/**
 * The in-app calling STATE, mounted above the whole app (and its glass popup
 * layers) so anything rendered inside a popup can still reach `useCalls()`.
 * Inert until signed in: no signalling listener, no notification prompt.
 * The call UI itself (`CallOverlay`) is mounted in App.tsx INSIDE GlassProvider,
 * because a real Android background blur needs the app it blurs to be a sibling.
 */
function CallLayer({ children }: { children: ReactNode }) {
  const authed = useSession((s) => s.status === 'authed');
  usePushRegistration();
  useChatNotificationHealth();
  return (
    <CallProvider enabled={authed}>
      <UpdateProvider>
        <View style={layerStyles.fill}>
          <UpdateRequiredGate>{children}</UpdateRequiredGate>
        </View>
      </UpdateProvider>
    </CallProvider>
  );
}
