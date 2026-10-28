import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { MoreMenuScreen } from '../screens/more/MoreMenuScreen';
import { AccountScreen } from '../screens/more/AccountScreen';
import { ProfileScreen } from '../screens/more/ProfileScreen';
import { SettingsScreen } from '../screens/more/SettingsScreen';
import { MfaSettingsScreen } from '../screens/more/MfaSettingsScreen';
import { ActiveSessionsScreen } from '../screens/more/ActiveSessionsScreen';
import { MyActivityScreen } from '../screens/more/MyActivityScreen';
import { AboutScreen } from '../screens/more/AboutScreen';
import { MembersScreen } from '../screens/more/MembersScreen';
import { MemberDetailScreen } from '../screens/more/MemberDetailScreen';
import { OrgScreen } from '../screens/more/OrgScreen';
import { MailListScreen } from '../screens/more/MailListScreen';
import { MailDetailScreen } from '../screens/mail/MailDetailScreen';
import { MailComposeScreen } from '../screens/mail/MailComposeScreen';
import { ChannelsListScreen } from '../screens/more/ChannelsListScreen';
import { CreateChannelScreen } from '../screens/more/CreateChannelScreen';
import { ChannelDetailScreen } from '../screens/more/ChannelDetailScreen';
import { ChannelConversationScreen } from '../screens/more/ChannelConversationScreen';
import { ChannelMembersScreen } from '../screens/more/ChannelMembersScreen';
import { ChannelFilesScreen } from '../screens/more/ChannelFilesScreen';
import { StarHistoryScreen } from '../screens/more/StarHistoryScreen';
import { ChannelSettingsScreen } from '../screens/more/ChannelSettingsScreen';
import type { MoreStackParamList } from './types';
import { aboveBar, behindBar, useBarInset } from './barInset';

const Stack = createNativeStackNavigator<MoreStackParamList>();

export function MoreStackNavigator() {
  // Screens end above the bar unless they opt in to scrolling behind it (see ./barInset).
  const inset = useBarInset();
  return (
    <Stack.Navigator screenOptions={{ headerShown: false, animation: 'fade', ...aboveBar(inset) }}>
      <Stack.Screen name="MoreMenu" component={MoreMenuScreen} options={behindBar} />
      <Stack.Screen name="Account" component={AccountScreen} />
      <Stack.Screen name="Profile" component={ProfileScreen} />
      <Stack.Screen name="StarHistory" component={StarHistoryScreen} options={behindBar} />
      <Stack.Screen name="Settings" component={SettingsScreen} options={behindBar} />
      <Stack.Screen name="MfaSettings" component={MfaSettingsScreen} />
      <Stack.Screen name="ActiveSessions" component={ActiveSessionsScreen} options={behindBar} />
      <Stack.Screen name="MyActivity" component={MyActivityScreen} options={behindBar} />
      <Stack.Screen name="About" component={AboutScreen} />
      <Stack.Screen name="Members" component={MembersScreen} options={behindBar} />
      <Stack.Screen name="MemberDetail" component={MemberDetailScreen} />
      <Stack.Screen name="Org" component={OrgScreen} options={behindBar} />
      <Stack.Screen name="Mail" component={MailListScreen} options={behindBar} />
      <Stack.Screen name="MailDetail" component={MailDetailScreen} />
      <Stack.Screen name="MailCompose" component={MailComposeScreen} options={{ animation: 'slide_from_bottom' }} />
      <Stack.Screen name="Channels" component={ChannelsListScreen} options={behindBar} />
      <Stack.Screen name="CreateChannel" component={CreateChannelScreen} />
      <Stack.Screen name="ChannelDetail" component={ChannelDetailScreen} />
      <Stack.Screen name="ChannelConversation" component={ChannelConversationScreen} />
      <Stack.Screen name="ChannelMembers" component={ChannelMembersScreen} />
      <Stack.Screen name="ChannelFiles" component={ChannelFilesScreen} />
      <Stack.Screen name="ChannelSettings" component={ChannelSettingsScreen} />
    </Stack.Navigator>
  );
}
