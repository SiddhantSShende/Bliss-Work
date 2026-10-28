import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { HomeDashboardScreen } from '../screens/home/HomeDashboardScreen';
import type { HomeStackParamList } from './types';
import { useThemeColors } from '../theme/ThemeProvider';
import { aboveBar, behindBar, useBarInset } from './barInset';

const Stack = createNativeStackNavigator<HomeStackParamList>();

export function HomeStackNavigator() {
  // Screens end above the bar unless they opt in to scrolling behind it (see ./barInset).
  const inset = useBarInset();
  const colors = useThemeColors();
  return (
    <Stack.Navigator
      screenOptions={{
        headerStyle: { backgroundColor: colors.surface },
        headerTintColor: colors.fg,
        animation: 'fade',
        ...aboveBar(inset),
      }}
    >
      <Stack.Screen
        name="HomeDashboard"
        component={HomeDashboardScreen}
        options={{ headerShown: false, ...behindBar }}
      />
    </Stack.Navigator>
  );
}
