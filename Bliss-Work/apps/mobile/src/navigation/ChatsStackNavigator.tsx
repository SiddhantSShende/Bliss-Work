import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { ChatsListScreen } from '../screens/chats/ChatsListScreen';
import { ChatConversationScreen } from '../screens/chats/ChatConversationScreen';
import { NewChatScreen } from '../screens/chats/NewChatScreen';

import { MailDetailScreen } from '../screens/mail/MailDetailScreen';
import { MailComposeScreen } from '../screens/mail/MailComposeScreen';
import { CreateChannelScreen } from '../screens/more/CreateChannelScreen';
import { ChannelDetailScreen } from '../screens/more/ChannelDetailScreen';
import { ChannelConversationScreen } from '../screens/more/ChannelConversationScreen';
import { ChannelMembersScreen } from '../screens/more/ChannelMembersScreen';
import { ChannelFilesScreen } from '../screens/more/ChannelFilesScreen';
import { ChannelSettingsScreen } from '../screens/more/ChannelSettingsScreen';
import { gated } from '../featureControl/gates';

import type { ChatsStackParamList } from './types';
import { aboveBar, behindBar, useBarInset } from './barInset';

const Stack = createNativeStackNavigator<ChatsStackParamList>();

export function ChatsStackNavigator() {
  // Screens end above the bar unless they opt in to scrolling behind it (see ./barInset).
  const inset = useBarInset();
  return (
    <Stack.Navigator screenOptions={{ headerShown: false, animation: 'fade', ...aboveBar(inset) }}>
      <Stack.Screen name="ChatsList" component={ChatsListScreen} options={behindBar} />
      <Stack.Screen name="ChatConversation" component={gated(ChatConversationScreen, 'module.chats')} />
      <Stack.Screen name="NewChat" component={gated(NewChatScreen, 'module.chats')} />
      <Stack.Screen name="MailDetail" component={gated(MailDetailScreen, 'module.mail')} />
      <Stack.Screen name="MailCompose" component={gated(MailComposeScreen, 'module.mail')} options={{ animation: 'slide_from_bottom' }} />
      <Stack.Screen name="CreateChannel" component={gated(CreateChannelScreen, 'module.channels')} />
      <Stack.Screen name="ChannelDetail" component={gated(ChannelDetailScreen, 'module.channels')} />
      <Stack.Screen name="ChannelConversation" component={gated(ChannelConversationScreen, 'module.channels')} />
      <Stack.Screen name="ChannelMembers" component={gated(ChannelMembersScreen, 'module.channels')} />
      <Stack.Screen name="ChannelFiles" component={gated(ChannelFilesScreen, 'module.channels')} />
      <Stack.Screen name="ChannelSettings" component={gated(ChannelSettingsScreen, 'module.channels')} />
    </Stack.Navigator>
  );
}
