export type ConfigValueType<T extends string, C> = { type: T; content: C };

export type ConfigValue =
	| ConfigValueType<'bool', boolean>
	| ConfigValueType<'string', string>
	| ConfigValueType<'int', ConfigNum>
	| ConfigValueType<'float', ConfigNum>
	| ConfigValueType<'enum', { index: number; options: string[] }>
	| ConfigValueType<'flags', { indicies: number[]; options: string[] }>;

export type ConfigEntry = {
	name: string;
	description: string | null;
	default: ConfigValue | null;
	value: ConfigValue;
};

export type ConfigSection = {
	name: string;
	entries: ConfigEntry[];
};

export type ConfigFileData = {
	displayName: string;
	relativePath: string;
	sections: ConfigSection[];
	metadata: ConfigFileMetadata | null;
};

export type ConfigFileMetadata = {
	modName: string;
	modVersion: string;
};

export type ConfigNum = {
	value: number;
	range: ConfigRange | null;
};

export type ConfigRange = {
	start: number;
	end: number;
};

export type ConfigFileType<T extends string, C = {}> = { type: T } & C;

export type BaseConfigFile = { relativePath: string; displayName: string | null };

export type ConfigFile = BaseConfigFile &
	(
		| ConfigFileType<'ok', ConfigFileData>
		| ConfigFileType<'err', { error: string }>
		| ConfigFileType<'unsupported'>
	);

export type ProfileInfo = {
	id: number;
	name: string;
	modCount: number;
	sync: SyncProfileInfo | null;
	customArgs: string;
	missing: boolean;
	/// Whether the published mods differ from what the remote server is
	/// known to have. `null` when either is unknown.
	serverUpdatePending: boolean | null;
};

export type SyncProfileInfo = {
	id: string;
	owner: SyncUser;
	syncedAt: string;
	updatedAt: string;
	missing: boolean;
	preserveExtras: boolean;
	/// Full names of the published mods, or `null` before the first update
	/// that recorded them.
	syncedMods: string[] | null;
};

export type ListedSyncProfile = {
	id: string;
	name: string;
	community: string;
	createdAt: string;
	updatedAt: string;
};

export type SyncUser = {
	discordId: string;
	name: string;
	displayName: string;
	avatar: string | null;
};

export type SyncPublishMode =
	| { kind: 'mods' }
	| { kind: 'config'; files: string[]; removeFiles: string[] }
	| { kind: 'both'; files: string[]; removeFiles: string[] };

export type SyncConfigFileStatus = 'new' | 'modified' | 'published' | 'removed';

export type SyncConfigFileInfo = {
	path: string;
	size: number | null;
	status: SyncConfigFileStatus;
};

export type PendingSyncConfigReason = 'modifiedLocally' | 'deletedLocally';

export type SyncConfigUpdatePolicy = 'ask' | 'alwaysApply' | 'alwaysKeep';

export type SyncConfigReviewItem = {
	path: string;
	reason: PendingSyncConfigReason | 'newFile' | 'publishedUpdate';
};

export type SyncConfigPolicyEntry = {
	path: string;
	policy: SyncConfigUpdatePolicy;
};

export type SyncConfigReviewState = {
	pending: SyncConfigReviewItem[];
	declined: SyncConfigReviewItem[];
	policies: SyncConfigPolicyEntry[];
};

export type SyncConfigApplyReport = {
	installed: string[];
	pending: SyncConfigReviewItem[];
};

export type ManagedGameInfo = {
	profiles: ProfileInfo[];
	activeId: number;
};

export type GameInfo = {
	active: Game;
	lastUpdated: string;
	all: Game[];
	favorites: string[];
};

export enum Backend {
	Thunderstore = 'Thunderstore',
	Hexium = 'Hexium'
}

export type Mod = {
	name: string;
	description: string | null;
	categories: string[] | null;
	version: string | null;
	author: string | null;
	rating: number | null;
	downloads: number | null;
	fileSize: number;
	websiteUrl: string | null;
	donateUrl: string | null;
	dependencies: string[] | null;
	suggestions: string[] | null;
	isPinned: boolean;
	isDeprecated: boolean;
	containsNsfw: boolean;
	uuid: string;
	versionUuid: string;
	lastUpdated: string | null;
	versions: ModVersion[];
	type: ModType;
	icon: string | null;
	backend: Backend;
};

export type DeduplicatedMod<T> = {
	thunderstore: T | null;
	hexium: T | null;
};

export type BrowsedMod = {
	isInstalled: boolean;
	data: DeduplicatedMod<Mod>;
};

export type ProfileMod = {
	enabled: boolean;
	configFile: string | null;
	alternateBackend: AlternateBackendInfo | null;
	data: Mod;
};

export type AlternativeReason = 'newer' | 'deprecatedHere' | 'delisted' | 'olderButNotDeprecated';

export type AlternateBackendInfo = {
	backend: Backend;
	packageUuid: string;
	latestVersion: string;
	latestVersionUuid: string;
	reason: AlternativeReason | null;
};

export type ModVersion = {
	name: string;
	uuid: string;
};

export enum ModType {
	Local = 'local',
	Remote = 'remote'
}

export type SortBy =
	| 'newest'
	| 'name'
	| 'author'
	| 'lastUpdated'
	| 'downloads'
	| 'rating'
	| 'installDate'
	| 'custom'
	| 'diskSpace';

export type SortOrder = 'ascending' | 'descending';

export type QueryModsArgs = {
	searchTerm: string;
	includeCategories: string[];
	excludeCategories: string[];
	includeNsfw: boolean;
	includeDeprecated: boolean;
	includeDisabled: boolean;
	includeEnabled: boolean;
	sortBy: SortBy;
	sortOrder: SortOrder;
	maxCount: number | null;
};

export type QueryModsArgsWithoutMax = Omit<QueryModsArgs, 'maxCount'>;

export type ConfigEntryId = {
	file: { relativePath: string };
	section: ConfigSection;
	entry: ConfigEntry;
};

export type Dependant = {
	fullName: string;
	uuid: string;
	backend: Backend;
};

export type UnknownMod = Dependant & {
	alternative?: AlternateBackendInfo;
};

export type DependantWithVersion = {
	fullName: string;
	preferredVersion: string | null;
	backend: Backend;
};

export type ModId = {
	packageUuid: string;
	versionUuid: string;
	backend: Backend;
};

export type ModActionResponse =
	| { type: 'done' }
	| { type: 'hasDependants'; dependants: Dependant[] };

export type InstallTask = 'download' | 'extract' | 'install';

export type InstallEvent =
	| { type: 'show' }
	| { type: 'hide'; reason: 'done' | 'error' | 'cancelled' }
	| { type: 'addCount'; mods: number; bytes: number }
	| { type: 'addProgress'; mods: number; bytes: number }
	| { type: 'setTask'; name: string; task: InstallTask };

export type FetchEvent =
	| { type: 'start'; backend: Backend }
	| { type: 'progress'; backend: Backend; mods: number }
	| { type: 'done'; backend: Backend };

export type ModpackArgs = {
	name: string;
	description: string;
	author: string;
	categories: string[];
	nsfw: boolean;
	readme: string;
	changelog: string;
	versionNumber: string;
	iconPath: string;
	websiteUrl: string;
	includeDisabled: boolean;
	includeFileMap: Map<string, boolean>;
	backend: Backend;
};

export type ModpackInfo = {
	args: ModpackArgs;
	hexiumExclusive: boolean;
};

export type ExportFile = {
	path: string;
	size: number;
	included: boolean;
};

export type ExportResult<T = {}> =
	| ({ type: 'success' } & T)
	| ({ type: 'tooLarge' } & { size: number });

export type ExportCodeResult = ExportResult<{ code: string; backend: Backend }>;

export type DedicatedServerInfo = {
	platforms: Platform[];
	defaultPort: number;
};

export type ServerLocation = 'local' | 'remote';
export type RemoteAuthentication = 'password' | 'privateKey' | 'agent';
export type RemoteProtocol = 'sftp' | 'ftp' | 'ftps';
export type RestartPolicy = 'manual' | 'immediate' | 'whenEmpty';
export type HostProvider = 'none' | 'datHost';

export type TransportSettings = {
	protocol: RemoteProtocol;
	host: string;
	port: number;
	username: string;
	serverDirectory: string;
	authentication: RemoteAuthentication;
	privateKeyPath: string;
	trustedHostKey: string | null;
	trustedCertificate: string | null;
};

export type HostSettings = {
	provider: HostProvider;
	datHostServerId: string;
	datHostUsername: string;
};

export type RemoteServerSettings = TransportSettings & {
	hostControl: HostSettings;
};

export type GameServerSettings = {
	type: 'valheim';
	serverName: string;
	world: string;
	port: number;
	publicServer: boolean;
	crossplay: boolean;
};

export type LocalServerSettings = {
	game: GameServerSettings;
	extraArgs: string;
};

export type ProfileServerSettings = {
	location: ServerLocation;
	local: LocalServerSettings;
	remote: RemoteServerSettings;
	syncDialog?: SyncDialogPreferences;
};

export type SyncDialogPreferences = { restartPolicy: RestartPolicy };

/// Which of the profile's server credentials exist in the credential
/// store. The values themselves are never exposed to the frontend.
export type SavedServerCredentials = {
	gamePassword: boolean;
	sftpPassword: boolean;
	ftpPassword: boolean;
	sshKeyPassphrase: boolean;
	datHostPassword: boolean;
};

export type RemoteConnectionTestResult =
	| { status: 'connected'; fingerprint: string | null; encrypted: boolean }
	| { status: 'hostKeyUntrusted'; fingerprint: string }
	| { status: 'certificateUntrusted'; fingerprint: string };

// ---------- selective server synchronization ----------

export type DeploySelection = {
	includeMods: boolean;
	includeConfigs: boolean;
	applyConfigs: string[];
	restoreConfigs: string[];
	declineConfigs: string[];
};

export type UploadKind = 'payload' | 'config';
export type PlanUpload = {
	path: string;
	size: number;
	kind: UploadKind;
};

export type ConfigAction =
	| { action: 'markApplied' }
	| { action: 'write' }
	| { action: 'decline' }
	| { action: 'pending'; reason: PendingSyncConfigReason }
	| { action: 'unapplied' };

export type PlanConfigEntry = {
	path: string;
	policy: SyncConfigUpdatePolicy;
} & ConfigAction;

export type DeploymentPlan = {
	hash: string;
	publicationRevision: string;
	modsRevision: string;
	modsPhase: boolean;
	configsPhase: boolean;
	uploads: PlanUpload[];
	uploadBytes: number;
	removals: string[];
	directoryRemovals: string[];
	unchangedFiles: number;
	configEntries: PlanConfigEntry[];
	/// Remote payload files Gale has never owned. Shown for review,
	/// never deleted by the deployment.
	unmanaged: string[];
};

export type OperationStatus = 'succeeded' | 'partial' | 'failed';
export type RestartOutcome =
	| 'notRequired'
	| 'awaitingManual'
	| 'awaitingEmpty'
	| 'restarted'
	| 'startupUnverified'
	| 'failed';

export type OperationSummary = {
	uploadedFiles: number;
	uploadedBytes: number;
	removedFiles: number;
	configWrites: number;
	unchangedFiles: number;
};

export type OperationRecord = {
	id: string;
	publicationRevision: string | null;
	modsRevision: string | null;
	status: OperationStatus;
	summary: OperationSummary;
	restart: RestartOutcome;
	error: string | null;
	startedAt: string;
	finishedAt: string;
};

/// The subset of the remote deployment state the UI displays.
export type ServerDeploymentState = {
	version: number;
	operationSeq: number;
	modsRevision: string | null;
	restartRequired: boolean;
	lastOperation: OperationRecord | null;
};

export type ServerSyncPreview = {
	plan: DeploymentPlan;
	warnings: string[];
	clientOnlyMods: ClientOnlyMod[];
};

/// A published mod tagged as client-only, and whether it goes on the server.
/// `requiredBy` names the deployed mod that needs it, when that is the only
/// reason it is deployed.
export type ClientOnlyMod = {
	name: string;
	deploy: boolean;
	requiredBy: string | null;
};

export type ServerSyncResult = {
	plan: DeploymentPlan;
	summary: OperationSummary;
	warnings: string[];
	failedConfigWrites: string[];
	restart: RestartOutcome;
	state: ServerDeploymentState;
};

/// Which published mods are on the server. `incomplete` means a deployment
/// stopped partway, so the files match no publication.
export type DeployedMods = { kind: 'incomplete' } | { kind: 'revision'; revision: string };

/// How a restart asked for after a deployment went.
export type ServerRestartResult = {
	restart: RestartOutcome;
	warning: string | null;
};

export type ServerStateSummary = {
	deployedMods: DeployedMods | null;
	restartRequired: boolean;
	lastOperation: OperationRecord | null;
};

export type ServerSyncStatus = {
	server: ServerStateSummary | null;
	publicationRevision: string | null;
	credentialRequired: boolean;
	warnings: string[];
};

export type ServerSyncPhase =
	| 'fetchingPublication'
	| 'stagingPayload'
	| 'connecting'
	| 'readingState'
	| 'refreshingState'
	| 'scanningPayload'
	| 'verifyingPayload'
	| 'checkingConfigs'
	| 'buildingPlan'
	| 'finalizingPreview'
	| 'removingFiles'
	| 'uploadingPayload'
	| 'writingConfigs'
	| 'persistingState'
	| 'applyingRestart';

export type ServerSyncOperationProgress = {
	runId: string;
	operation: 'preview' | 'deploy';
	status: 'running' | 'succeeded' | 'failed';
	phase: ServerSyncPhase;
	completedPhases: number;
	totalPhases: number;
	completed: number;
	total: number | null;
	completedBytes: number | null;
	totalBytes: number | null;
	item: string | null;
};

export type DedicatedServerStatus =
	| { state: 'stopped' }
	| {
			state: 'running';
			stopping: boolean;
			profileId: number;
			gameSlug: string;
			pid: number;
			serverDir: string;
	  };

export type Game = {
	name: string;
	slug: string;
	platforms: Platform[];
	favorite: boolean;
	modLoader: ModLoader;
	popular: boolean;
	backends: Backend[];
	dedicatedServer: DedicatedServerInfo | null;
};

export enum ModLoader {
	BepInEx = 'BepInEx',
	MelonLoader = 'MelonLoader',
	Northstar = 'Northstar',
	GDWeave = 'GDWeave',
	ReturnOfModding = 'ReturnOfModding',
	BepisLoader = 'BepisLoader',
	Shimloader = 'Shimloader',
	Lovely = 'Lovely'
}

export type PackageCategory = {
	name: string;
	slug: string;
};

export type FiltersResponse = {
	results: PackageCategory[];
};

export type LaunchMode =
	| { type: 'launcher'; content?: undefined }
	| { type: 'direct'; content: { instances: number; intervalSecs: number } };

export type AvailableUpdate = {
	fullName: string;
	ignore: boolean;
	isCrossBackend: boolean;
	updatedId: ModId;
	old: string;
	new: string;
};

export type ProfileQuery = {
	mods: ProfileMod[];
	totalModCount: number;
	unknownMods: UnknownMod[];
	updates: AvailableUpdate[];
};

export type ImportData =
	| ({ type: 'legacy' } & LegacyImportData)
	| ({ type: 'sync' } & SyncImportData);

export type LegacyImportData = {
	manifest: ProfileManifest;
	path: string;
	deleteAfterImport: boolean;
	missingMods: string[];
};

export type SyncImportData = {
	manifest: ProfileManifest;
	id: string;
	created_at: string;
	updated_at: string;
	owner: SyncUser;
};

type ProfileManifest = {
	profileName: string;
	mods: ProfileManifestMod[];
	community: string | null;
	ignoredUpdates: string[];
};

type ProfileManifestMod = {
	name: string;
	enabled: string;
	version: {
		major: number;
		minor: number;
		patch: number;
		pre?: string;
		build?: string;
	};
	source: Backend;
};

export type R2ImportData = {
	path: string;
	profiles: string[];
	include: boolean[];
};

export type ImportOptions = {
	config?: ImportConfigOption;
	merge?: boolean;
};

export enum ImportConfigOption {
	All = 'All',
	Safe = 'Safe',
	None = 'None'
}

export type UploadSubmissionResult = {
	hidden?: boolean;
};

export type Prefs = {
	dataDir: string;
	cacheDir: string;
	fetchModsAutomatically: boolean;
	pullBeforeLaunch: boolean;
	zoomFactor: number;
	language: string;
	gamePrefs: Map<string, GamePrefs>;
	backendSkipConfirm: boolean;
};

export enum Backends {
	All = 'All',
	Thunderstore = 'Thunderstore',
	Hexium = 'Hexium'
}

export type GamePrefs = {
	dirOverride: string | null;
	customArgs: string;
	launchMode: LaunchMode;
	platform: Platform | null;
	showSteamLaunchOptions: boolean;
	backend: Backends;
};

export type Platform = 'steam' | 'epicGames' | 'oculus' | 'origin' | 'xboxStore';

export type ContextItem = {
	label: string;
	icon?: string;
	onclick: () => void;
	children?: ContextItem[];
};

export type ModContextItem<T = Mod> = {
	label: string;
	icon?: string;
	showFor?: (mod: T, locked: boolean) => boolean;
	onclick: (mod: T) => void;
	children?: (mod: T) => ModContextItem<T>[];
};

export type Zoom = { factor: number } | { delta: number };

export type MarkdownType = 'readme' | 'changelog';

export interface LaunchOption {
	arguments: string;
	type: string | null;
	description: string | null;
}
export type MissingProfileAction = { type: 'locate'; newPath: string } | { type: 'delete' };

export type Folder = {
	id: string;
	children: ListItem[];
};

export type ListItem =
	| {
			type: 'mod';
			mod: ProfileMod;
	  }
	| {
			type: 'folder';
			folder: Folder;
	  };

export type RgbaColor = [number, number, number, number];
