import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { TasksListScreen } from '../screens/tasks/TasksListScreen';
import { TaskDetailScreen } from '../screens/tasks/TaskDetailScreen';
import { AssignTaskScreen } from '../screens/tasks/AssignTaskScreen';
import { TasksCalendarScreen } from '../screens/tasks/TasksCalendarScreen';
import { gated } from '../featureControl/gates';
import type { TasksStackParamList } from './types';
import { aboveBar, behindBar, useBarInset } from './barInset';

const Stack = createNativeStackNavigator<TasksStackParamList>();

export function TasksStackNavigator() {
  // Screens end above the bar unless they opt in to scrolling behind it (see ./barInset).
  const inset = useBarInset();
  return (
    <Stack.Navigator screenOptions={{ headerShown: false, animation: 'fade', ...aboveBar(inset) }}>
      <Stack.Screen name="TasksList" component={gated(TasksListScreen, 'module.tasks')} options={behindBar} />
      <Stack.Screen name="TaskDetail" component={gated(TaskDetailScreen, 'module.tasks')} />
      <Stack.Screen name="AssignTask" component={gated(AssignTaskScreen, 'module.tasks')} />
      <Stack.Screen name="TasksCalendar" component={gated(TasksCalendarScreen, 'module.tasks')} options={behindBar} />
    </Stack.Navigator>
  );
}
