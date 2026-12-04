#import <UIKit/UIKit.h>

extern void chat_lifecycle(bool active);
extern void chat_edited(const char *text);

@interface ChatBar : UIStackView <UITextFieldDelegate>
@property(nonatomic,strong) UITextField *field;
@property(nonatomic,strong) UIButton *send;
@property(nonatomic) BOOL submitted;
@end

@implementation ChatBar
- (void)pressed {
    if (self.field.markedTextRange || !self.send.enabled || !self.field.text.length) return;
    self.submitted = YES;
    [self.field resignFirstResponder];
}
- (BOOL)textFieldShouldReturn:(UITextField *)field { [self pressed]; return NO; }
- (void)changed {
    if (!self.field.markedTextRange) chat_edited(self.field.text.UTF8String);
}
- (void)background:(NSNotification *)note { chat_lifecycle(false); }
- (void)foreground:(NSNotification *)note { chat_lifecycle(true); }
@end

// All bridge functions run on the RNDR/UIKit event-loop thread.
void *composer_attach(void *raw) {
    UIView *parent = (__bridge UIView *)raw;
    ChatBar *bar = [[ChatBar alloc] init];
    bar.translatesAutoresizingMaskIntoConstraints = NO;
    bar.spacing = 10;
    bar.alignment = UIStackViewAlignmentCenter;
    bar.accessibilityIdentifier = @"composer";
    UITextField *field = [[UITextField alloc] init];
    field.borderStyle = UITextBorderStyleRoundedRect;
    field.placeholder = @"Message"; field.accessibilityLabel = @"Message";
    field.autocapitalizationType = UITextAutocapitalizationTypeSentences;
    field.returnKeyType = UIReturnKeySend; field.delegate = bar;
    field.font = [UIFont preferredFontForTextStyle:UIFontTextStyleBody];
    field.adjustsFontForContentSizeCategory = YES;
    bar.field = field;
    [field addTarget:bar action:@selector(changed) forControlEvents:UIControlEventEditingChanged];
    UIButton *send = [UIButton buttonWithType:UIButtonTypeSystem];
    send.configuration = [UIButtonConfiguration filledButtonConfiguration];
    [send setTitle:@"Send" forState:UIControlStateNormal];
    send.tintColor = [UIColor colorWithRed:0.10 green:0.38 blue:0.33 alpha:1];
    [send addTarget:bar action:@selector(pressed) forControlEvents:UIControlEventTouchUpInside];
    send.accessibilityIdentifier = @"send-message";
    bar.send = send;
    [bar addArrangedSubview:field]; [bar addArrangedSubview:send];
    [parent addSubview:bar];
    [NSLayoutConstraint activateConstraints:@[
        [bar.leadingAnchor constraintEqualToAnchor:parent.safeAreaLayoutGuide.leadingAnchor constant:16],
        [bar.trailingAnchor constraintEqualToAnchor:parent.safeAreaLayoutGuide.trailingAnchor constant:-16],
        [bar.bottomAnchor constraintEqualToAnchor:parent.keyboardLayoutGuide.topAnchor constant:-6],
        [bar.heightAnchor constraintEqualToConstant:48],
        [send.widthAnchor constraintEqualToConstant:76],
        [send.heightAnchor constraintEqualToConstant:44],
        [field.heightAnchor constraintEqualToConstant:44]
    ]];
    NSNotificationCenter *nc = [NSNotificationCenter defaultCenter];
    [nc addObserver:bar selector:@selector(background:) name:UISceneDidEnterBackgroundNotification object:parent.window.windowScene];
    [nc addObserver:bar selector:@selector(foreground:) name:UISceneWillEnterForegroundNotification object:parent.window.windowScene];
    bar.hidden = YES;
    return (__bridge_retained void *)bar;
}
float composer_update(void *raw, bool visible, bool enabled, const char *draft) {
    ChatBar *bar = (__bridge ChatBar *)raw;
    if (!visible && !bar.hidden) [bar.field resignFirstResponder];
    bar.hidden = !visible;
    bar.send.enabled = enabled;
    if (!bar.field.markedTextRange && !bar.field.isFirstResponder) {
        NSString *value = [NSString stringWithUTF8String:draft];
        if (![bar.field.text isEqualToString:value]) bar.field.text = value;
    }
    [bar.superview layoutIfNeeded];
    return CGRectGetMinY(bar.frame);
}
bool composer_take_submit(void *raw) {
    ChatBar *bar = (__bridge ChatBar *)raw;
    BOOL value = bar.submitted; bar.submitted = NO; return value;
}
void composer_detach(void *raw) {
    ChatBar *bar = (__bridge_transfer ChatBar *)raw;
    [[NSNotificationCenter defaultCenter] removeObserver:bar];
    [bar removeFromSuperview];
}
