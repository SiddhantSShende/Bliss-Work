import { memo, useMemo, type ReactNode } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { Bell, Building2, CalendarDays, ChevronDown, ChevronRight, Clock, LayoutGrid, Zap, type LucideIcon } from 'lucide-react-native';
import { Logo } from '../../components/Logo';
import { Avatar } from '../../components/Avatar';
import { Badge } from '../../components/Badge';
import { EmptyState } from '../../components/EmptyState';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { withAlpha } from '../../lib/color';
import { activityAgo } from '../../lib/homeFormat';
import type { ActivityItem } from '../../lib/recentActivity';
import { spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

/** Radius shared by the big cards, and by the rows inside them (smaller, so the nesting reads as nesting). */
export const CARD_RADIUS = 26;
const ROW_RADIUS = 18;

function useStyles() {
  const colors = useThemeColors();
  return { colors, styles: useMemo(() => createStyles(colors), [colors]) };
}

/** A rounded-square icon holder: the soft accent tint with a hairline edge, used by every section and row. */
export function IconTile({ icon: Icon, size = 48 }: { icon: LucideIcon; size?: number }) {
  const { colors, styles } = useStyles();
  return (
    <View style={[styles.tile, { width: size, height: size, borderRadius: Math.round(size * 0.3) }]}>
      <Icon size={Math.round(size * 0.5)} color={colors.icon} strokeWidth={2} />
    </View>
  );
}

/** Icon tile + title on the left, anything (a date chip, "See all") on the right. */
function CardHeader({ icon, title, right }: { icon: LucideIcon; title: string; right?: ReactNode }) {
  const { styles } = useStyles();
  return (
    <View style={styles.cardHeader}>
      <IconTile icon={icon} size={42} />
      <Text style={styles.cardTitle} numberOfLines={1} accessibilityRole="header">
        {title}
      </Text>
      {right}
    </View>
  );
}

// ── header ────────────────────────────────────────────────────────────────────────────────────────────────────────

/** The app icon and the two-tone wordmark ("Bliss" in the text colour, "Work" in the accent), and the bell. */
export function HomeHeader({ unread, onBell }: { unread: number; onBell: () => void }) {
  const { colors, styles } = useStyles();
  return (
    <View style={styles.header}>
      <View style={styles.brand} accessible accessibilityRole="header" accessibilityLabel="BlissWork">
        <Logo size={40} />
        <Text style={styles.wordmark}>
          Bliss<Text style={{ color: colors.accent }}>Work</Text>
        </Text>
      </View>
      <Pressable
        style={styles.bell}
        accessibilityRole="button"
        accessibilityLabel={unread > 0 ? `Notifications, ${unread} unread` : 'Notifications'}
        onPress={onBell}
        hitSlop={4}
      >
        <Bell color={colors.fg} size={26} />
        {unread > 0 ? (
          <View style={styles.bellBadge}>
            <Badge count={unread} />
          </View>
        ) : null}
      </Pressable>
    </View>
  );
}

// ── organization ──────────────────────────────────────────────────────────────────────────────────────────────────

/** The wide workspace card: icon, current organization (with a switch cue when there is more than one), the count of
 *  organizations, and an arrow. */
export function OrgCard({ name, subtitle, canSwitch, onPress }: { name: string; subtitle: string; canSwitch: boolean; onPress: () => void }) {
  const { colors, styles } = useStyles();
  return (
    <GlassSurface borderRadius={CARD_RADIUS} style={styles.fullWidth}>
      <Pressable
        style={({ pressed }) => [styles.orgInner, pressed && styles.pressed]}
        onPress={onPress}
        accessibilityRole="button"
        accessibilityLabel={canSwitch ? `Switch organization. Current: ${name}` : `Workspace ${name}`}
      >
        <IconTile icon={Building2} size={56} />
        <View style={styles.orgText}>
          <View style={styles.orgNameRow}>
            <Text style={styles.orgName} numberOfLines={1}>
              {name}
            </Text>
            {canSwitch ? <ChevronDown size={18} color={colors.muted} /> : null}
          </View>
          <Text style={styles.orgSub} numberOfLines={1}>
            {subtitle}
          </Text>
        </View>
        <ChevronRight size={24} color={colors.muted} />
      </Pressable>
    </GlassSurface>
  );
}

// ── Today's Overview ──────────────────────────────────────────────────────────────────────────────────────────────

export interface OverviewRow {
  key: string;
  icon: LucideIcon;
  title: string;
  subtitle: string;
  /** Already formatted ("03", "99+", "–"). */
  count: string;
  /** For the screen reader: the figure in words. */
  spoken: string;
  onPress: () => void;
}

export const OverviewCard = memo(function OverviewCardImpl({ date, rows }: { date: string; rows: readonly OverviewRow[] }) {
  const { colors, styles } = useStyles();
  return (
    <GlassSurface borderRadius={CARD_RADIUS} style={[styles.fullWidth, styles.card]}>
      <CardHeader
        icon={LayoutGrid}
        title="Today's Overview"
        right={
          <View style={styles.dateChip} accessible accessibilityLabel={`Today, ${date}`}>
            <CalendarDays size={16} color={colors.fg} />
            <Text style={styles.dateText}>{date}</Text>
          </View>
        }
      />
      <View style={styles.rows}>
        {rows.map((r) => (
          <Pressable
            key={r.key}
            style={({ pressed }) => [styles.overviewRow, pressed && styles.pressed]}
            onPress={r.onPress}
            accessibilityRole="button"
            accessibilityLabel={`${r.title}: ${r.spoken}`}
          >
            <IconTile icon={r.icon} size={52} />
            <View style={styles.rowText}>
              <Text style={styles.rowTitle} numberOfLines={1}>
                {r.title}
              </Text>
              <Text style={styles.rowSub} numberOfLines={1}>
                {r.subtitle}
              </Text>
            </View>
            <Text style={styles.count}>{r.count}</Text>
            <ChevronRight size={20} color={colors.muted} />
          </Pressable>
        ))}
      </View>
    </GlassSurface>
  );
});

// ── Quick Actions ─────────────────────────────────────────────────────────────────────────────────────────────────

export interface QuickAction {
  key: string;
  icon: LucideIcon;
  label: string;
  onPress: () => void;
}

export const QuickActionsCard = memo(function QuickActionsCardImpl({ actions }: { actions: readonly QuickAction[] }) {
  const { colors, styles } = useStyles();
  return (
    <GlassSurface borderRadius={CARD_RADIUS} style={[styles.fullWidth, styles.card]}>
      <CardHeader icon={Zap} title="Quick Actions" />
      <View style={styles.actionsRow}>
        {actions.map((a, i) => (
          <View key={a.key} style={styles.actionSlot}>
            {i > 0 ? <View style={styles.actionDivider} /> : null}
            <Pressable
              style={({ pressed }) => [styles.action, pressed && styles.pressed]}
              onPress={a.onPress}
              accessibilityRole="button"
              accessibilityLabel={a.label}
            >
              <View style={styles.actionCircle}>
                <a.icon size={28} color={colors.icon} strokeWidth={2} />
              </View>
              <Text style={styles.actionLabel} numberOfLines={1}>
                {a.label}
              </Text>
            </Pressable>
          </View>
        ))}
      </View>
    </GlassSurface>
  );
});

// ── Recent Activity ───────────────────────────────────────────────────────────────────────────────────────────────

export interface RecentActivityProps {
  items: readonly ActivityItem[];
  loading: boolean;
  /** Every source failed (a single failing source just shows the others). */
  failed: boolean;
  error?: unknown;
  onRetry: () => void;
  /** Photo for an actor id, when the directory has one. */
  avatarOf: (actorId: string | undefined) => string | null | undefined;
  onOpen: (item: ActivityItem) => void;
}

export const RecentActivityCard = memo(function RecentActivityCardImpl({ items, loading, failed, error, onRetry, avatarOf, onOpen }: RecentActivityProps) {
  const { colors, styles } = useStyles();
  return (
    <View style={styles.activitySection}>
      <View style={styles.activityHeader}>
        <View style={styles.clockWrap}>
          <Clock size={24} color={colors.fg} />
        </View>
        <Text style={styles.cardTitle} accessibilityRole="header">
          Recent Activity
        </Text>
      </View>
      <GlassSurface borderRadius={22} style={styles.fullWidth}>
        {items.length === 0 && loading ? (
          <LoadingState label="Loading activity..." />
        ) : items.length === 0 && failed ? (
          <ErrorState title="Unable to load activity" error={error} onRetry={onRetry} />
        ) : items.length === 0 ? (
          <EmptyState icon={Clock} title="No recent activity" subtitle="Messages and tasks from your teammates will show up here." />
        ) : (
          items.map((it, i) => (
            <Pressable
              key={it.key}
              onPress={() => onOpen(it)}
              style={({ pressed }) => [styles.activityRow, i > 0 && styles.activityDivider, pressed && styles.pressed]}
              accessibilityRole="button"
              accessibilityLabel={`${it.actorName}, ${it.description}, ${activityAgo(it.at)}${it.fresh ? ', new' : ''}`}
            >
              {/* A fixed-width slot, so rows without a dot line up with rows that have one. */}
              <View style={styles.dotSlot}>{it.fresh ? <View style={styles.dot} /> : null}</View>
              <Avatar name={it.actorName} src={avatarOf(it.actorId)} size={50} />
              <View style={styles.activityText}>
                <Text style={styles.activityName} numberOfLines={1}>
                  {it.actorName}
                </Text>
                <Text style={styles.activityDesc} numberOfLines={2}>
                  {it.description}
                </Text>
              </View>
              <Text style={styles.activityTime} numberOfLines={1}>
                {activityAgo(it.at)}
              </Text>
            </Pressable>
          ))
        )}
      </GlassSurface>
    </View>
  );
});

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    fullWidth: { alignSelf: 'stretch' },
    pressed: { opacity: 0.82 },
    tile: { backgroundColor: colors.accentSoft, borderWidth: StyleSheet.hairlineWidth * 2, borderColor: withAlpha(colors.accent, 0.28), alignItems: 'center', justifyContent: 'center' },

    header: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', minHeight: 48 },
    brand: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
    wordmark: { fontSize: 30, fontWeight: '800', color: colors.fg, letterSpacing: -0.3 },
    bell: { width: 48, height: 48, alignItems: 'center', justifyContent: 'center', marginRight: -8 },
    bellBadge: { position: 'absolute', top: 2, right: 0 },

    orgInner: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.lg, paddingHorizontal: spacing.lg },
    orgText: { flex: 1, minWidth: 0, gap: 3 },
    orgNameRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    orgName: { flexShrink: 1, color: colors.fg, fontSize: 21, fontWeight: '700' },
    orgSub: { color: colors.muted, fontSize: 15 },

    card: { padding: spacing.md, gap: spacing.md },
    cardHeader: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingHorizontal: 4, paddingTop: 2 },
    cardTitle: { flex: 1, color: colors.fg, fontSize: 21, fontWeight: '700' },
    dateChip: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 14, height: 38, borderRadius: 19, backgroundColor: colors.surface2 },
    dateText: { color: colors.fg, fontSize: 14, fontWeight: '600' },

    rows: { gap: 10 },
    overviewRow: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.md,
      minHeight: 78,
      paddingHorizontal: spacing.md,
      borderRadius: ROW_RADIUS,
      backgroundColor: colors.surface2,
      borderWidth: StyleSheet.hairlineWidth * 2,
      borderColor: colors.border,
    },
    rowText: { flex: 1, minWidth: 0, gap: 2 },
    rowTitle: { color: colors.fg, fontSize: 18, fontWeight: '600' },
    rowSub: { color: colors.muted, fontSize: 14 },
    count: { color: colors.fg, fontSize: 30, fontWeight: '700', fontVariant: ['tabular-nums'], minWidth: 48, textAlign: 'right' },

    actionsRow: { flexDirection: 'row', alignItems: 'stretch', paddingBottom: spacing.sm },
    actionSlot: { flex: 1, flexDirection: 'row', alignItems: 'center' },
    actionDivider: { width: StyleSheet.hairlineWidth * 2, height: 64, backgroundColor: colors.border },
    action: { flex: 1, alignItems: 'center', gap: spacing.sm, paddingVertical: spacing.sm },
    actionCircle: {
      width: 66,
      height: 66,
      borderRadius: 33,
      backgroundColor: colors.accentSoft,
      borderWidth: StyleSheet.hairlineWidth * 2,
      borderColor: withAlpha(colors.accent, 0.28),
      alignItems: 'center',
      justifyContent: 'center',
    },
    actionLabel: { color: colors.fg, fontSize: 16, fontWeight: '600' },

    activitySection: { gap: spacing.md },
    activityHeader: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingHorizontal: 4 },
    clockWrap: { width: 42, height: 42, alignItems: 'center', justifyContent: 'center' },
    activityRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.md, paddingRight: spacing.lg, paddingLeft: spacing.sm },
    activityDivider: { borderTopWidth: StyleSheet.hairlineWidth * 2, borderTopColor: colors.border },
    dotSlot: { width: 14, alignItems: 'center' },
    dot: { width: 8, height: 8, borderRadius: 4, backgroundColor: colors.accent },
    activityText: { flex: 1, minWidth: 0, gap: 3 },
    activityName: { color: colors.fg, fontSize: 18, fontWeight: '600' },
    activityDesc: { color: colors.muted, fontSize: 15, lineHeight: 21 },
    // Own column: a long description wraps inside `activityText` and can never run under the time.
    activityTime: { alignSelf: 'flex-start', paddingTop: 2, color: colors.muted, fontSize: 14 },
  });
}
