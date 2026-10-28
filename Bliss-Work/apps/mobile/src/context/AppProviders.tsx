import { useEffect, useState, type ReactNode } from 'react';
import { ActivityIndicator, View } from 'react-native';
import { QueryClientProvider } from '@tanstack/react-query';
import { RuntimeProvider } from '@taskboard/app/lib/runtime';
import { refreshSession } from '@taskboard/app/lib/refresh';
import { useSession } from '@taskboard/app/store/session';
import { ThemeProvider, useThemeColors } from '../theme/ThemeProvider';
import { CallProvider } from '../calls/CallProvider';
import { config, queryClient } from './appRuntime';
import { usePushRegistration } from '../hooks/usePushRegistration';
import { useChatNotificationHealth } from '../hooks/useChatNotificationHealth';

export function AppProviders({ children }: { children: ReactNode }) {
  return (
    <ThemeProvider>
      <QueryClientProvider client={queryClient}>
        <RuntimeProvider config={config}>
          <SessionBootstrap>
            <CallLayer>{children}</CallLayer>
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
    (async () => {
      const s = await refreshSession(config.authBase, config.persistToken, config.getRefreshToken);
      if (!s) useSession.getState().clear();
      if (alive) setReady(true);
    })();
    return () => {
      alive = false;
    };
  }, []);

  if (!ready || status === 'loading') {
    return (
      <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.bg }}>
        <ActivityIndicator color={colors.accent} size="large" />
      </View>
    );
  }
  return <>{children}</>;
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
      <View style={{ flex: 1 }}>{children}</View>
    </CallProvider>
  );
}
