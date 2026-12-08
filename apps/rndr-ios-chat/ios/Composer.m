#import <UIKit/UIKit.h>
#include <string.h>
#ifdef MEDOUSA_LIVE
#import <Network/Network.h>
extern void chat_path_changed(void);
#endif

extern void chat_lifecycle(bool active);
extern void chat_edited(const char *text);
extern bool chat_submit(const char *text);

@interface ChatBar : UIStackView <UITextFieldDelegate>
@property(nonatomic,strong) UITextField *field;
@property(nonatomic,strong) UIButton *send;
@property(nonatomic) BOOL submitted;
@property(nonatomic) BOOL awaitingDraft;
#ifdef MEDOUSA_LIVE
@property(nonatomic,strong) nw_path_monitor_t monitor;
#endif
@end

@implementation ChatBar
- (void)pressed {
    if (self.submitted || self.field.markedTextRange || !self.send.enabled || !self.field.text.length) return;
    if (!chat_submit(self.field.text.UTF8String)) return;
    self.submitted = YES;
    self.awaitingDraft = YES;
    self.send.enabled = NO;
    self.field.text = @"";
    [self.field resignFirstResponder];
}
- (BOOL)textFieldShouldReturn:(UITextField *)field { [self pressed]; return NO; }
- (void)changed {
    self.awaitingDraft = NO;
    if (!self.field.markedTextRange) chat_edited(self.field.text.UTF8String);
}
- (void)background:(NSNotification *)note { self.submitted = NO; chat_lifecycle(false); }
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
#ifdef MEDOUSA_LIVE
    bar.monitor = nw_path_monitor_create();
    __block nw_path_t previous = nil;
    nw_path_monitor_set_update_handler(bar.monitor, ^(nw_path_t path) {
        if (previous && !nw_path_is_equal(previous, path) &&
            UIApplication.sharedApplication.applicationState == UIApplicationStateActive) chat_path_changed();
        previous = path;
    });
    nw_path_monitor_set_queue(bar.monitor, dispatch_get_main_queue());
    nw_path_monitor_start(bar.monitor);
#endif
    bar.hidden = YES;
    return (__bridge_retained void *)bar;
}
float composer_update(void *raw, bool visible, bool enabled, const char *draft) {
    ChatBar *bar = (__bridge ChatBar *)raw;
    if (bar.hidden == visible) {
        if (!visible) [bar.field resignFirstResponder];
        bar.hidden = !visible;
        if (visible) [bar.superview layoutIfNeeded];
    }
    if (bar.send.enabled != enabled) bar.send.enabled = enabled;
    if (draft && visible && !bar.field.markedTextRange && (!bar.field.isFirstResponder || bar.awaitingDraft)) {
        bar.awaitingDraft = NO;
        const char *current = bar.field.text.UTF8String;
        if (!current || strcmp(current, draft) != 0) bar.field.text = [NSString stringWithUTF8String:draft];
    }
    // UIKit already lays out the keyboard guide. Text and Send changes do not
    // alter the constraints, so don't force layout on every RNDR frame.
    return CGRectGetMinY(bar.frame);
}
bool composer_take_submit(void *raw) {
    ChatBar *bar = (__bridge ChatBar *)raw;
    BOOL value = bar.submitted; bar.submitted = NO; return value;
}
void composer_detach(void *raw) {
    ChatBar *bar = (__bridge_transfer ChatBar *)raw;
#ifdef MEDOUSA_LIVE
    nw_path_monitor_cancel(bar.monitor);
#endif
    [[NSNotificationCenter defaultCenter] removeObserver:bar];
    [bar removeFromSuperview];
}

#ifdef MEDOUSA_LIVE
extern void chat_invite(const char *);
void composer_invite(void *raw) {
    ChatBar *bar = (__bridge ChatBar *)raw;
    UIAlertController *alert = [UIAlertController alertControllerWithTitle:@"Pair workshop"
        message:@"Paste the full invite from your workshop." preferredStyle:UIAlertControllerStyleAlert];
    [alert addTextFieldWithConfigurationHandler:^(UITextField *field) {
        field.secureTextEntry = YES;
        field.autocorrectionType = UITextAutocorrectionTypeNo;
        field.autocapitalizationType = UITextAutocapitalizationTypeNone;
        field.accessibilityLabel = @"Full pairing invite";
    }];
    [alert addAction:[UIAlertAction actionWithTitle:@"Cancel" style:UIAlertActionStyleCancel handler:nil]];
    [alert addAction:[UIAlertAction actionWithTitle:@"Pair" style:UIAlertActionStyleDefault handler:^(__unused UIAlertAction *action) {
        UITextField *field = alert.textFields.firstObject;
        if (field.text.length) chat_invite(field.text.UTF8String);
        field.text = @"";
    }]];
    [bar.window.rootViewController presentViewController:alert animated:YES completion:nil];
}
#endif
