use sqlx::PgPool;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Notify;

use crate::{
    auth::{
        service::AuthService,
        session::SessionRepository,
    },
    features::{
        restaurant::{
            repository::RestaurantRepository,
            service::RestaurantService
        },
        app_setup::{
            repository::AppSetupRepository,
            service::AppSetupService
        },
        user::{
            repository::UserRepository,
            service::UserService
        },
        item::{
            repository::ItemRepository,
            service::ItemService
        },
        menu::{
            repository::MenuRepository,
            service::MenuService
        },
        order::{
            repository::OrderRepository,
            service::OrderService
        },
        offer::{
            repository::OfferRepository,
            service::OfferService
        },
        availability::{
            repository::AvailabilityRepository,
            service::AvailabilityService
        },
        menu_scan::service::MenuScanService,
        email::EmailService,
        live::LiveEvents,
        sms::OvhSmsClient,
        stats::cache::StatsCache,
    }
};

#[derive(Clone)]
pub struct AppState {
    /// Raw database pool — used by handlers that run ad-hoc queries
    /// (e.g. notification events).
    pub db: PgPool,
    pub setup_completed: Arc<std::sync::atomic::AtomicBool>,
    pub restaurant_service: RestaurantService,
    pub setup_service: AppSetupService,
    pub setup_repository: AppSetupRepository,
    pub user_service: UserService,
    pub item_service: ItemService,
    pub menu_service: MenuService,
    pub order_service: OrderService,
    pub offer_service: OfferService,
    pub availability_service: AvailabilityService,
    pub auth_service: AuthService,
    pub session_repository: SessionRepository,
    /// Shared handle used to wake the background scheduler when data it cares
    /// about changes (e.g. session created/updated/closed, order settings
    /// changed). Call `scheduler_notify.notify_one()` after any such mutation.
    pub scheduler_notify: Arc<Notify>,
    pub menu_scan_service: MenuScanService,
    /// Directory where uploaded images are stored.
    pub upload_dir: PathBuf,
    /// Optional email service — `None` if SMTP is not configured.
    pub email_service: Option<EmailService>,
    /// Public base URL used in email links.
    pub base_url: String,
    /// HMAC secret for signing/verifying notification payloads.
    /// `None` if `NOTIFICATION_SECRET` is not set.
    pub notification_secret: Option<String>,
    /// OVH SMS client used as fallback when the Shortcut doesn't confirm.
    /// `None` if the `OVH_*` variables are not set.
    pub sms_client: Option<OvhSmsClient>,
    /// Bearer token the iPhone automation uses to post restaurant replies to
    /// `/api/incoming-sms`. Separate from `notification_secret`, which never
    /// leaves the server. `None` disables the endpoint.
    pub incoming_sms_token: Option<String>,
    /// Changes pushed to open pages. Fed by the listener started in `main`.
    pub live: LiveEvents,
    /// Invalidated by `live` when the database announces a relevant change.
    pub stats_cache: StatsCache,
}

impl AppState {
    pub fn with_incoming_sms_token(mut self, token: Option<String>) -> Self {
        self.incoming_sms_token = token;
        self
    }
}

pub fn build_state(
    setup_completed: Arc<std::sync::atomic::AtomicBool>,
    db: PgPool,
    scheduler_notify: Arc<Notify>,
    upload_dir: PathBuf,
    email_service: Option<EmailService>,
    base_url: String,
    notification_secret: Option<String>,
    sms_client: Option<OvhSmsClient>,
) -> AppState {

    // Create repositories
    let setup_repository = AppSetupRepository::new(db.clone());
    let restaurant_repository = RestaurantRepository::new(db.clone());
    let user_repository = UserRepository::new(db.clone());
    let item_repository = ItemRepository::new(db.clone());
    let menu_repository = MenuRepository::new(db.clone(), item_repository.clone());
    let order_repository = OrderRepository::new(db.clone());
    let offer_repository = OfferRepository::new(db.clone());
    let availability_repository = AvailabilityRepository::new(db.clone());
    let session_repository = SessionRepository::new(db.clone());

    // Create services
    let auth_service = AuthService::new(user_repository.clone(), session_repository.clone())
        .with_email(email_service.clone(), base_url.clone());
    let setup_service = AppSetupService::new(setup_repository.clone(), auth_service.clone());
    let restaurant_service = RestaurantService::new(restaurant_repository);
    let user_service = UserService::new(user_repository);
    let item_service = ItemService::new(item_repository);
    let menu_service = MenuService::new(menu_repository, setup_repository.clone());
    let offer_service = OfferService::new(offer_repository);
    let availability_service = AvailabilityService::new(availability_repository);
    let order_service = OrderService::new(order_repository, offer_service.clone(), scheduler_notify.clone());
    let menu_scan_service = MenuScanService::new(db.clone());

    let stats_cache = StatsCache::default();

    AppState {
        db,
        setup_completed,
        restaurant_service,
        setup_service,
        setup_repository,
        user_service,
        item_service,
        menu_service,
        order_service,
        offer_service,
        availability_service,
        auth_service,
        session_repository,
        menu_scan_service,
        scheduler_notify,
        upload_dir,
        email_service,
        base_url,
        notification_secret,
        sms_client,
        incoming_sms_token: None,
        live: LiveEvents::new(stats_cache.clone()),
        stats_cache,
    }
}