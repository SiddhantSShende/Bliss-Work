import { Alert } from 'react-native';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { TasksStackParamList } from '../../navigation/types';
import { NewTaskForm, type TaskCreated } from './NewTaskForm';

type Props = NativeStackScreenProps<TasksStackParamList, 'AssignTask'>;

const DONE: Record<TaskCreated['allocation'], { title: string; body: string }> = {
  NOW: { title: 'Task sent', body: 'Your task has been assigned.' },
  SCHEDULED: { title: 'Task scheduled', body: 'It will be assigned at the time you chose.' },
  RECURRING: { title: 'Recurring task set up', body: 'It will repeat automatically.' },
};

/**
 * New Task (route `AssignTask`, opened from the Tasks tab, Home's shortcut and `blisswork://assign-task`).
 * The form itself — `NewTaskForm` — is shared with the launcher's Quick Task, so there is one task-creation UI.
 */
export function AssignTaskScreen({ navigation }: Props) {
  return (
    <NewTaskForm
      onClose={() => navigation.goBack()}
      onCreated={({ allocation }) => {
        Alert.alert(DONE[allocation].title, DONE[allocation].body);
        navigation.goBack();
      }}
    />
  );
}
