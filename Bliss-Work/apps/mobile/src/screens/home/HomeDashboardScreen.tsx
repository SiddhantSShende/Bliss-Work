import { useCallback, useMemo, useState } from 'react';
import { View, Text, ScrollView, StyleSheet, Pressable, RefreshControl } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { BottomTabNavigationProp } from '@react-navigation/bottom-tabs';
import type { FeatureId } from '@taskboard/app/lib/featureControl/catalogue';
import { Mail, Video, MessageCircle, ChevronRight, CheckSquare } from 'lucide-react-native';
import type { UserDTO } from '@taskboard/shared';
import { displayNameOf } from '@taskboard/app/lib/userLabel';
import { useSession } from '@taskboard/app/store/session';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { useThemeColors } from '../../theme/ThemeProvider';
import { useMyOrgs } from '../../hooks/useMyOrgs';
import { useResetOnTabLeave } from '../../hooks/useResetOnTabLeave';
import { useConversations } from '../../hooks/useConversations';
import { useChannels } from '../../hooks/useChannels';
import { useNotifications } from '../../hooks/useNotifications';
import { useMailInbox } from '../../hooks/useMailInbox';
import { useMeetings } from '../../hooks/useMeetings';
import { useTasks } from '../../hooks/useTasks';
import { useDirectory } from '../../hooks/useDirectory';
import { useOpenDirectMessage } from '../../hooks/useOpenDirectMessage';
import { usePresence } from '../../hooks/usePresence';
import { useCalls } from '../../calls/CallProvider';
import { Avatar } from '../../components/Avatar';
import { EmptyState } from '../../components/EmptyState';
import { RecentTaskCard, RECENT_TASK_CARD_HEIGHT } from './RecentTaskCard';
import { sameDay } from '../../lib/meetings';
import { isOutgoing } from '@taskboard/app/lib/mailView';
import { recentTasks } from '../../lib/recentTasks';
import { countText, greeting, overviewDate } from '../../lib/homeFormat';
import { spacing, type ThemeColors } from '../../constants/theme';
import type { AppTabParamList } from '../../navigation/types';
import { NotificationsSheet } from '../chats/NotificationsSheet';
import { MemberPreviewSheet } from './MemberPreviewSheet';
import { HomeHeader, OrgCard, OverviewCard, QuickActionsCard, type OverviewRow, type QuickAction } from './HomeSections';
import { OrgSwitcherSheet } from '../../components/OrgSwitcherSheet';
import { padForBar, useBarInset } from '../../navigation/barInset';
import { ConfigBanner } from '../../featureControl/ConfigBanner';
import { FeatureGate } from '../../featureControl/gates';
import { useMobileFeatureControl } from '../../featureControl/context';

const MEMBER_PREVIEW_LIMIT = 8;

// Which remotely-controllable module each Home tile / quick action belongs to.
const OVERVIEW_FEATURE: Record<string, FeatureId> = { mail: 'module.mail', meet: 'module.meetings', chat: 'module.chats', task: 'module.tasks' };
const ACTION_FEATURE: Record<string, FeatureId> = { mail: 'module.mail', meeting: 'module.meetings', chat: 'module.chats', task: 'module.tasks' };

/**
 * Home: a live snapshot of the signed-in user's workspace. Every figure comes
 * from the same queries the other tabs use (mail inbox, conversations, upcoming
 * calls, assigned tasks, notifications) and every tile/button navigates to the
 * screen that owns the data. Pull down to refresh everything.
 */
export function HomeDashboardScreen({ navigation }: any) {
  const colors = useThemeColors();
  const insets = useSafeAreaInsets();
  const styles = useMemo(() => StyleSheet.create(createStyles(colors)), [colors]);
  const barInset = useBarInset();
  const user = useSession((s) => s.user);
  const [notificationsOpen, setNotificationsOpen] = useState(false);
  const [orgSwitcherOpen, setOrgSwitcherOpen] = useState(false);
  const [previewMember, setPreviewMember] = useState<UserDTO | null>(null);
  // Back on Home after visiting another tab: the plain dashboard, no sheet left open.
  useResetOnTabLeave(() => {
    setNotificationsOpen(false);
    setOrgSwitcherOpen(false);
    setPreviewMember(null);
  });
  const { startDirectCall } = useCalls();
  // Remote configuration: a switched-off module's tile/action/section is not offered (screens are also guarded, see navigation/).
  const { features } = useMobileFeatureControl();

  const orgs = useMyOrgs();
  const conversations = useConversations();
  const channels = useChannels();
  const notifications = useNotifications();
  const mail = useMailInbox();
  const { upcoming } = useMeetings();
  const { assigned } = useTasks();
  const directory = useDirectory('');
  const members = directory.all;
  const shownMembers = members.slice(0, MEMBER_PREVIEW_LIMIT);
  const online = usePresence(shownMembers.map((m) => m.id));

  const activeOrg = orgs.data?.find((o) => o.active) ?? orgs.data?.[0];
  const orgName = user?.orgName || activeOrg?.orgName || 'Workspace';
  // Only worth a switcher once there is something to switch between — a
  // single-org account keeps today's tap-through-to-More behavior unchanged.
  const canSwitchOrg = (orgs.data?.length ?? 0) > 1;

  const unreadChats = conversations.data?.reduce((sum, c) => sum + c.unread, 0) ?? 0;
  const unreadMails = mail.data?.pages.flatMap((p) => p.items).reduce((sum, it) => (isOutgoing(it) ? sum : sum + it.unreadCount), 0) ?? 0;
  const now = new Date();
  const meetingsToday = upcoming.data?.filter((c) => c.scheduledAt && sameDay(new Date(c.scheduledAt), now)).length ?? 0;
  const pendingTasks = assigned.data?.filter((t) => t.myStatus === 'SENT' || t.myStatus === 'ACKNOWLEDGED').length ?? 0;
  const notificationsUnread = notifications.data?.filter((n) => !n.read).length ?? 0;
  // Recent Tasks: the latest tasks assigned to me (the same query the Tasks tab reads), at most 5.
  const latestTasks = useMemo(() => recentTasks(assigned.data), [assigned.data]);

  const queries = [orgs, conversations, channels, notifications, mail, upcoming, assigned];
  const refreshing = queries.some((q) => q.isRefetching && !q.isLoading);
  const allFailed = queries.every((q) => q.isError);
  const refresh = useCallback(() => {
    queries.forEach((q) => void q.refetch());
    void directory.refetch();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [queries, directory.refetch]);

  const tabs = () => navigation.getParent() as BottomTabNavigationProp<AppTabParamList> | undefined;
  const go = {
    org: () => tabs()?.navigate('More', { screen: 'MoreMenu' }),
    mail: () => tabs()?.navigate('Chats', { screen: 'ChatsList', params: { tab: 'mail' } }),
    meetings: () => tabs()?.navigate('Meetings', { screen: 'MeetingsList' }),
    chats: () => tabs()?.navigate('Chats', { screen: 'ChatsList', params: { tab: 'chats' } }),
    tasks: () => tabs()?.navigate('Tasks', { screen: 'TasksList' }),
    task: (taskId: string) => tabs()?.navigate('Tasks', { screen: 'TaskDetail', params: { taskId } }),
    // `initial: false` keeps the Chats list under a full-screen destination opened from another tab, so Back returns to it.
    compose: () => tabs()?.navigate('Chats', { screen: 'MailCompose', initial: false }),
    schedule: () => tabs()?.navigate('Meetings', { screen: 'ScheduleMeeting' }),
    newChat: () => tabs()?.navigate('Chats', { screen: 'NewChat' }),
    assign: () => tabs()?.navigate('Tasks', { screen: 'AssignTask' }),
  };

  const { open: openDm } = useOpenDirectMessage((conversationId, peerId) => {
    const peer = members.find((m) => m.id === peerId);
    const peerName = peer ? displayNameOf({ peerDisplayName: peer.displayName, peerUsername: peer.username }) : '';
    tabs()?.navigate('Chats', { screen: 'ChatConversation', initial: false, params: { conversationId, peerId, peerName } });
  });
  const messageMember = (m: UserDTO) => {
    setPreviewMember(null);
    void openDm(m.id).catch(() => undefined);
  };
  const callMember = (m: UserDTO, media: 'audio' | 'video') => {
    setPreviewMember(null);
    startDirectCall(m.id, m.displayName, media);
  };

  const firstName = user?.displayName?.split(' ')[0] ?? '';

  // Counts come straight from the queries above; until one has loaded it reads "–", never a made-up zero.
  const allOverviewRows: OverviewRow[] = [
    { key: 'mail', icon: Mail, title: 'Unread Mails', subtitle: 'New emails in your inbox', count: countText(unreadMails, !!mail.data), spoken: `${unreadMails}`, onPress: go.mail },
    { key: 'meet', icon: Video, title: 'Meetings Today', subtitle: 'Your scheduled meetings', count: countText(meetingsToday, !!upcoming.data), spoken: `${meetingsToday}`, onPress: go.meetings },
    { key: 'chat', icon: MessageCircle, title: 'Unread Chats', subtitle: 'Messages across channels', count: countText(unreadChats, !!conversations.data), spoken: `${unreadChats}`, onPress: go.chats },
    { key: 'task', icon: CheckSquare, title: 'Pending Tasks', subtitle: 'Tasks that need your attention', count: countText(pendingTasks, !!assigned.data), spoken: `${pendingTasks}`, onPress: go.tasks },
  ];
  const overviewRows = allOverviewRows.filter((r) => features[OVERVIEW_FEATURE[r.key]]);
  const allActions: QuickAction[] = [
    { key: 'mail', icon: Mail, label: 'Mail', onPress: go.compose },
    { key: 'meeting', icon: Video, label: 'Meeting', onPress: go.schedule },
    { key: 'chat', icon: MessageCircle, label: 'Chat', onPress: go.newChat },
    { key: 'task', icon: CheckSquare, label: 'Task', onPress: go.assign },
  ];
  const actions = allActions.filter((a) => features[ACTION_FEATURE[a.key]]);

  const tasksLoading = assigned.isLoading;
  const tasksFailed = assigned.isError && !assigned.data;

  return (
    <View style={styles.container}>
      <ScrollView
        contentContainerStyle={padForBar([styles.content, { paddingTop: insets.top + spacing.lg }], barInset)}
        showsVerticalScrollIndicator={false}
        refreshControl={<RefreshControl refreshing={refreshing} onRefresh={refresh} tintColor={colors.accent} />}
      >
        <HomeHeader unread={notificationsUnread} onBell={() => setNotificationsOpen(true)} />

        <ConfigBanner />

        {allFailed ? (
          <ErrorState title="Unable to load your workspace" error={mail.error} onRetry={refresh} />
        ) : (
          <>
            <OrgCard
              name={orgName}
              subtitle={orgs.data ? `${orgs.data.length} ${orgs.data.length === 1 ? 'organization' : 'organizations'}` : 'Loading...'}
              canSwitch={canSwitchOrg}
              onPress={() => (canSwitchOrg ? setOrgSwitcherOpen(true) : go.org())}
            />

            <OrgSwitcherSheet visible={orgSwitcherOpen} onClose={() => setOrgSwitcherOpen(false)} />

            <View style={styles.greetingSection}>
              <Text style={styles.greetingTitle} numberOfLines={2}>
                {greeting(now.getHours())}
                {firstName ? `, ${firstName}` : ''} 👋
              </Text>
              <Text style={styles.greetingSub}>Here's what's happening today</Text>
            </View>

            <OverviewCard date={overviewDate(now)} rows={overviewRows} />

            <QuickActionsCard actions={actions} />

            <FeatureGate feature="module.tasks">
              <View style={styles.section}>
                <View style={styles.sectionHeader}>
                  <Text style={styles.sectionTitle}>Recent Tasks</Text>
                  {latestTasks.length > 0 ? (
                    <Pressable onPress={go.tasks} hitSlop={8} accessibilityRole="button" accessibilityLabel="View all tasks">
                      <Text style={styles.viewAll}>View all</Text>
                    </Pressable>
                  ) : null}
                </View>
                {tasksLoading ? (
                  <GlassSurface blur={false} style={[styles.fullWidth, styles.taskPlaceholder]}>
                    <LoadingState label="Loading tasks..." />
                  </GlassSurface>
                ) : tasksFailed ? (
                  <GlassSurface blur={false} style={[styles.fullWidth, styles.taskPlaceholder]}>
                    <ErrorState title="Unable to load tasks" error={assigned.error} onRetry={() => void assigned.refetch()} />
                  </GlassSurface>
                ) : latestTasks.length === 0 ? (
                  <GlassSurface blur={false} style={[styles.fullWidth, styles.taskPlaceholder]}>
                    <EmptyState icon={CheckSquare} title="No recent tasks" />
                  </GlassSurface>
                ) : (
                  latestTasks.map((t) => <RecentTaskCard key={t.taskId} task={t} onPress={go.task} />)
                )}
              </View>
            </FeatureGate>

            <FeatureGate feature="module.members">
              <View style={styles.section}>
                <View style={styles.sectionHeader}>
                  <Text style={styles.sectionTitle}>Members</Text>
                  {members.length > MEMBER_PREVIEW_LIMIT ? (
                    <Pressable onPress={() => tabs()?.navigate('More', { screen: 'Members' })} hitSlop={8}>
                      <Text style={styles.viewAll}>See all ({members.length})</Text>
                    </Pressable>
                  ) : null}
                </View>
                <GlassSurface style={[styles.fullWidth, styles.listCard]}>
                  {directory.isLoading ? (
                    <LoadingState label="Loading members..." />
                  ) : directory.isError && members.length === 0 ? (
                    <ErrorState title="Unable to load members" error={directory.error} onRetry={() => void directory.refetch()} />
                  ) : shownMembers.length === 0 ? (
                    <Text style={styles.emptyText}>No other members in this workspace yet.</Text>
                  ) : (
                    shownMembers.map((m, i) => (
                      <Pressable
                        key={m.id}
                        onPress={() => setPreviewMember(m)}
                        style={[styles.memberRow, i > 0 && styles.memberDivider]}
                        accessibilityRole="button"
                        accessibilityLabel={`Open ${m.displayName}`}
                      >
                        <Avatar name={m.displayName} src={m.avatarUrl} size={40} online={online.has(m.id)} />
                        <View style={styles.memberText}>
                          <Text style={styles.memberName} numberOfLines={1}>{m.displayName}</Text>
                          <Text style={styles.memberMeta} numberOfLines={1}>
                            {m.roles.includes('org_admin') ? 'Admin' : 'Member'} · {online.has(m.id) ? 'Online' : 'Offline'}
                          </Text>
                        </View>
                        <ChevronRight color={colors.muted} size={16} />
                      </Pressable>
                    ))
                  )}
                </GlassSurface>
              </View>
            </FeatureGate>
          </>
        )}
      </ScrollView>

      <MemberPreviewSheet
        member={previewMember}
        online={previewMember ? online.has(previewMember.id) : false}
        onClose={() => setPreviewMember(null)}
        onMessage={messageMember}
        onCall={callMember}
      />

      <NotificationsSheet visible={notificationsOpen} onClose={() => setNotificationsOpen(false)} />
    </View>
  );
}

/** One rhythm for the whole page: the gap between sections, and between a section's title and its content. */
const SECTION_GAP = spacing.xl;
const ITEM_GAP = spacing.md;

function createStyles(colors: ThemeColors) {
  return {
    container: { flex: 1, backgroundColor: 'transparent' },
    // One left/right boundary for everything: the page padding. Every block below is full width inside it.
    content: { paddingHorizontal: spacing.lg, paddingBottom: spacing.xl, gap: SECTION_GAP },
    fullWidth: { alignSelf: 'stretch' },
    greetingSection: { gap: 4 },
    greetingTitle: { color: colors.fg, fontSize: 30, fontWeight: '800', letterSpacing: -0.3 },
    greetingSub: { color: colors.muted, fontSize: 18 },
    section: { gap: ITEM_GAP },
    sectionHeader: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', minHeight: 24 },
    sectionTitle: { color: colors.fg, fontSize: 18, fontWeight: '700' },
    viewAll: { color: colors.accent, fontSize: 14, fontWeight: '600' },
    // Same height whether it holds a spinner, an error or the empty message, so the page does not jump when tasks arrive.
    taskPlaceholder: { minHeight: RECENT_TASK_CARD_HEIGHT, justifyContent: 'center' },
    listCard: { padding: spacing.md },
    emptyText: { color: colors.muted, fontSize: 14, textAlign: 'center', paddingVertical: spacing.md },
    memberRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    memberDivider: { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border, marginTop: spacing.md, paddingTop: spacing.md },
    memberText: { flex: 1, minWidth: 0 },
    memberName: { color: colors.fg, fontSize: 14, fontWeight: '600' },
    memberMeta: { color: colors.muted, fontSize: 12, marginTop: 2 },
  } as const;
}
