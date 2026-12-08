import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { MeetingsListScreen } from '../screens/meetings/MeetingsListScreen';
import { ScheduleMeetingScreen } from '../screens/meetings/ScheduleMeetingScreen';
import { MeetingsAllScreen } from '../screens/meetings/MeetingsAllScreen';
import { MeetingDetailScreen } from '../screens/meetings/MeetingDetailScreen';
import { gated } from '../featureControl/gates';
import type { MeetingsStackParamList } from './types';
import { aboveBar, behindBar, useBarInset } from './barInset';

const Stack = createNativeStackNavigator<MeetingsStackParamList>();

export function MeetingsStackNavigator() {
  // Screens end above the bar unless they opt in to scrolling behind it (see ./barInset).
  const inset = useBarInset();
  return (
    <Stack.Navigator screenOptions={{ headerShown: false, animation: 'fade', ...aboveBar(inset) }}>
      <Stack.Screen name="MeetingsList" component={gated(MeetingsListScreen, 'module.meetings')} options={behindBar} />
      <Stack.Screen name="ScheduleMeeting" component={gated(ScheduleMeetingScreen, 'module.meetings')} />
      <Stack.Screen name="MeetingsAll" component={gated(MeetingsAllScreen, 'module.meetings')} options={behindBar} />
      <Stack.Screen name="MeetingDetail" component={gated(MeetingDetailScreen, 'module.meetings')} options={behindBar} />
    </Stack.Navigator>
  );
}
