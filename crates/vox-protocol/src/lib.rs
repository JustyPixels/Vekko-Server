pub mod attachments;
pub mod auth;
pub mod communities;
pub mod error;
pub mod friends;
pub mod health;
pub mod ids;
pub mod messaging;
pub mod permissions;
pub mod redacted;
pub mod runtime;
pub mod validation;
pub mod voice;

pub const PROTOCOL_VERSION: u32 = 1;
pub const MIN_CLIENT_VERSION: &str = "0.1.0";

pub use attachments::{AttachmentDataDto, AttachmentDto, NotificationPreferencesDto};
pub use auth::{
    AuthTokensResponse, ForgotPasswordRequest, GenericMessageResponse, LoginRequest, LogoutRequest,
    ProfileStyleDto, PublicUserProfile, RefreshRequest, RegisterRequest, RegisterResponse,
    ResendVerificationRequest, ResetPasswordRequest, SessionSummary, SmtpTestRequest,
    SmtpTestResponse, UpdateProfileRequest, UserProfile, VerifyEmailRequest, WizardStepState,
};
pub use communities::{
    AdminCommunityRowDto, AuditLogEntryDto, BanMemberRequest, ChannelCategoryDto, ChannelDto,
    ChannelOrderItem, ChannelOverwriteRequest, ChannelPermissionsResponse, CommunityBanDto,
    CommunityDetails, CommunitySummary, CreateCategoryRequest, CreateChannelRequest,
    CreateCommunityRequest, CreateInviteRequest, CreateRoleRequest, InviteDto, MemberDto,
    ReorderChannelsRequest, RoleDto, ServerAdminOverviewDto, TimeoutMemberRequest,
    UpdateCategoryRequest, UpdateChannelRequest, UpdateCommunityRequest, UpdateRoleRequest,
};
pub use error::{ApiErrorBody, ApiErrorCode, ApiErrorEnvelope};
pub use friends::{
    BlockedUserDto, FriendRequestDto, FriendUserDto, FriendsOverviewResponse, PresenceUpdateData,
    SendFriendRequestPayload, SendFriendRequestResponse,
};
pub use health::{
    ComponentHealth, HealthResponse, ReadinessChecks, ReadinessResponse, ServerInfoResponse,
};
pub use ids::new_id;
pub use messaging::{
    CommunityEmojiDto, CreateMessageRequest, DmThreadDto, EditMessageRequest, GatewayClientFrame,
    GatewayHelloData, GatewayInvalidSessionData, GatewayResumeData, GatewayServerEvent,
    GatewayServerFrame, GifItemDto, GifSearchResponse, LinkEmbedDto, MarkReadRequest, MessageDto,
    MessagePageResponse, MessageReactionDto, MessageReplyPreview, MessageSearchResponse,
    OpenDmRequest, OutboxMessageDto, ReadStateDto, ThreadResponse,
};
pub use permissions::Permissions;
pub use redacted::Redacted;
pub use runtime::AppRuntimeInfo;
pub use voice::{
    AudioDeviceDto, AudioDeviceListDto, AudioLevelEvent, CallIceCandidateData, CallIdData,
    CallInviteData, CallMediaStateData, CallParticipantDto, CallSdpData, CallSessionDto,
    IceServerDto, IceServersResponse, SfuActiveSpeakersData, SfuBackendKind, SfuDiagnosticsData,
    SfuSignalMessage, SfuTokenResponse, SfuTrackHint, SfuTrackKind, VoiceChannelActionData,
    VoiceChannelMediaStateData, VoiceChannelParticipantDto, VoiceChannelStateDto,
    VoiceDiagnosticsDto, VoiceSettingsDto,
};
