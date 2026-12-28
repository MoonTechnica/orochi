import React, { useEffect, useState } from 'react';
import {
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  View,
} from 'react-native';
import { Text, TextInput } from './Text';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { usePrefs } from '../state/prefs';
import { DismissKeyboardOnTap, KeepKeyboard } from './keyboard';
import { Icon } from './Icon';
import { radius, scrim, space, type } from './theme';

export interface SheetAction {
  label: string;
  /** What choosing it means, under the label. */
  detail?: string;
  onPress: () => void;
  danger?: boolean;
  /** Set on every row of a choice: the one in force carries the check. */
  selected?: boolean;
  id?: string;
}

/** A bottom sheet of actions; tapping the backdrop closes it. */
export function Sheet({
  visible,
  children,
  title,
  actions,
  onClose,
}: {
  visible: boolean;
  children?: React.ReactNode;
  title?: string;
  actions: SheetAction[];
  onClose: () => void;
}) {
  const { colors, t } = usePrefs();
  const insets = useSafeAreaInsets();
  return (
    <Modal visible={visible} transparent animationType="fade" onRequestClose={onClose}>
      <View
        accessibilityViewIsModal
        style={{ flex: 1, backgroundColor: scrim, justifyContent: 'flex-end' }}
      >
        <Pressable
          style={{ position: 'absolute', top: 0, bottom: 0, left: 0, right: 0 }}
          onPress={onClose}
          accessibilityRole="button"
          accessibilityLabel={t('Close menu')}
        />
        <View
          style={{
            backgroundColor: colors.card,
            borderTopLeftRadius: 20,
            borderTopRightRadius: 20,
            paddingTop: space.lg,
            paddingBottom: insets.bottom + space.sm,
            marginLeft: insets.left,
            marginRight: insets.right,
            maxHeight: '80%',
          }}
        >
          {title ? (
            <Text
              numberOfLines={2}
              style={{
                color: colors.sub,
                fontSize: 13,
                fontWeight: '600',
                paddingHorizontal: space.lg + space.xs,
                paddingBottom: space.md,
              }}
            >
              {title}
            </Text>
          ) : null}
          <ScrollView
            style={{ flexGrow: 0, flexShrink: 1 }}
            contentContainerStyle={{ paddingHorizontal: space.lg }}
            alwaysBounceVertical={false}
          >
            {children}
            <View
              style={{
                backgroundColor: colors.raised,
                borderRadius: radius.card,
                overflow: 'hidden',
              }}
            >
              {actions.map((a, i) => (
                <Pressable
                  key={a.id ?? `${i}-${a.label}`}
                  accessibilityRole="button"
                  accessibilityLabel={a.detail ? `${a.label}, ${a.detail}` : a.label}
                  accessibilityState={
                    a.selected === undefined ? undefined : { selected: a.selected }
                  }
                  onPress={() => {
                    onClose();
                    a.onPress();
                  }}
                  style={({ pressed }) => ({
                    backgroundColor: pressed ? colors.mark : undefined,
                  })}
                >
                  <View
                    style={{
                      minHeight: 52,
                      marginLeft: space.lg,
                      paddingRight: space.lg,
                      paddingVertical: space.md,
                      flexDirection: 'row',
                      alignItems: 'center',
                      gap: space.md,
                      borderTopWidth: i ? StyleSheet.hairlineWidth : 0,
                      borderTopColor: colors.line,
                    }}
                  >
                    <View style={{ flex: 1, gap: 3 }}>
                      <Text
                        style={{
                          color: a.danger ? colors.dangerInk : colors.text,
                          fontSize: type.title,
                          fontWeight: a.detail || a.selected ? '600' : '400',
                        }}
                      >
                        {a.label}
                      </Text>
                      {a.detail ? (
                        <Text style={{ color: colors.sub, fontSize: 13, lineHeight: 19 }}>
                          {a.detail}
                        </Text>
                      ) : null}
                    </View>
                    {a.selected === undefined ? null : (
                      <View style={{ width: 22 }}>
                        {a.selected ? <Icon name="checkmark" color={colors.text} /> : null}
                      </View>
                    )}
                  </View>
                </Pressable>
              ))}
            </View>
          </ScrollView>
          <Pressable
            onPress={onClose}
            accessibilityRole="button"
            style={({ pressed }) => ({
              minHeight: 52,
              marginTop: space.sm,
              marginHorizontal: space.lg,
              borderRadius: radius.card,
              alignItems: 'center',
              justifyContent: 'center',
              backgroundColor: pressed ? colors.mark : colors.raised,
            })}
          >
            <Text style={{ color: colors.text, fontSize: type.title, fontWeight: '600' }}>
              {t(children ? 'Close' : 'Cancel')}
            </Text>
          </Pressable>
        </View>
      </View>
    </Modal>
  );
}

/** A one-line text prompt (Alert.prompt exists on iOS only). */
export function TextPrompt({
  visible,
  title,
  initial,
  placeholder,
  confirm,
  inline,
  onSubmit,
  onClose,
}: {
  visible: boolean;
  title: string;
  initial?: string;
  placeholder?: string;
  confirm: string;
  /** Drawn in place, not in a modal: iOS does not deliver touches to a modal opened over another. */
  inline?: boolean;
  onSubmit: (text: string) => void;
  onClose: () => void;
}) {
  const { colors, t } = usePrefs();
  const [value, setValue] = useState(initial ?? '');
  useEffect(() => {
    if (visible) setValue(initial ?? '');
  }, [visible, initial]);
  const card = (
    <KeepKeyboard style={{ backgroundColor: colors.card, borderRadius: 12, padding: 16, gap: 12 }}>
      <Text style={{ color: colors.text, fontSize: 17, fontWeight: '700' }}>{title}</Text>
      <TextInput
        value={value}
        onChangeText={setValue}
        placeholder={placeholder}
        placeholderTextColor={colors.sub}
        autoFocus
        accessibilityLabel={title}
        onSubmitEditing={() => {
          onClose();
          onSubmit(value.trim());
        }}
        style={{
          minHeight: 46,
          borderWidth: 1,
          borderColor: colors.line,
          borderRadius: 10,
          paddingHorizontal: 12,
          color: colors.text,
          fontSize: 16,
        }}
      />
      <View style={{ flexDirection: 'row', justifyContent: 'flex-end', gap: 8 }}>
        <Pressable
          accessibilityRole="button"
          onPress={onClose}
          style={{ minHeight: 44, justifyContent: 'center', padding: 10 }}
        >
          <Text style={{ color: colors.sub, fontSize: 16 }}>{t('Cancel')}</Text>
        </Pressable>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={confirm}
          onPress={() => {
            onClose();
            onSubmit(value.trim());
          }}
          style={{ minHeight: 44, justifyContent: 'center', padding: 10 }}
        >
          <Text style={{ color: colors.text, fontSize: 16, fontWeight: '700' }}>{confirm}</Text>
        </Pressable>
      </View>
    </KeepKeyboard>
  );
  if (inline) return visible ? card : null;
  return (
    <Modal visible={visible} transparent animationType="fade" onRequestClose={onClose}>
      <DismissKeyboardOnTap>
        <KeyboardAvoidingView
          behavior={Platform.OS === 'ios' ? 'padding' : undefined}
          style={{ flex: 1, backgroundColor: scrim, justifyContent: 'center', padding: 24 }}
        >
          {card}
        </KeyboardAvoidingView>
      </DismissKeyboardOnTap>
    </Modal>
  );
}
