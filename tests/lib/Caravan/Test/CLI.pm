package Caravan::Test::CLI;
# Port of Carton's and Carmel's xt/CLI.pm. The originals ran Carton::CLI / Carmel::App
# in-process; this runs the tool as a subprocess (`caravan carton|carmel ...` or the real
# script), so stdout, stderr and the exit code are what a user sees.
#
#   use Caravan::Test::CLI 'carmel';   # or 'carton'
#   use Caravan::Test::CLI 'carmel', removes_artifacts => 1;
#   use Caravan::Test::CLI 'caravan';     # caravan's main CLI: ->run("install") runs `caravan install`
#   my $app = cli(own_home => 1);   # its own CARAVAN_HOME (builds, build logs), shared downloads
#   my $app = cli(own_log => 1);    # its own CARAVAN_HOME for the build logs, the run's shared builds
#
# The test files of a run share one state dir per tool (see _env). A file that deletes
# an artifact from it (`$app->repo->find(...)->path->remove_tree`) says so with
# removes_artifacts: it then holds the state dir alone, and the files that only use it
# share it, so the release it deletes can't vanish from under another file running in
# parallel (pin.t's Class::Tiny 1.003 when snapshot.t deletes it).
use strict;
use warnings;
use Fcntl ();
use Caravan::Test;
use Path::Tiny ();

our $TOOL;
our $REMOVES_ARTIFACTS;

sub import {
    my($class, $tool, %opt) = @_;
    $TOOL = $tool or die "use Caravan::Test::CLI 'caravan'|'carton'|'carmel'";
    $REMOVES_ARTIFACTS = $opt{removes_artifacts};
    my $caller = caller;
    no strict 'refs';
    *{"$caller\::cli"} = \&cli;
}

sub cli {
    my $cli = Caravan::Test::TestCLI->new(tool => $TOOL, clean => $ENV{TEST_CLEAN}, @_);
    $cli->dir( Path::Tiny->tempdir(CLEANUP => !$ENV{NO_CLEANUP}) );
    warn "Temp directory: ", $cli->dir, "\n" if $ENV{NO_CLEANUP};
    # a home of its own, as cpanminus's harness gives each test file: every build is made
    # here, and build.log is this test's
    $cli->{home} = $cli->dir->child(".caravan-home") if $cli->{own_home} || $cli->{own_log};
    # own_log: build.log (and the work dirs) are this test's, but the builds are the shared
    # state dir's, as for a plain cli(): for a test that reads its build.log and doesn't
    # care whether the dists it needs are built now or were built by an earlier file. The
    # link is made now, so the test dir isn't empty when the first command runs.
    if ($cli->{own_log} && !$cli->{own_home} && !$cli->{clean}) {
        my $shared = Path::Tiny->new(Caravan::Test::TestCLI::_shared_state($TOOL))->child("caravan-home/builds");
        $shared->mkpath;
        $cli->{home}->mkpath;
        symlink "$shared", $cli->{home}->child("builds") or die "symlink: $!";
    }
    $cli;
}

package Caravan::Test::TestCLI;
use strict;
use warnings;
use Capture::Tiny qw(capture);
use File::pushd ();
use Path::Tiny ();
use Test::More;
use Caravan::Test::Snapshot;

# The suite root (the cwd the tests run from), like $TestCLI::DEV in Carmel's harness.
our $DEV = Path::Tiny->new(".")->absolute;
{ no warnings 'once'; *TestCLI::DEV = \$DEV; }

sub new {
    my($class, %args) = @_;
    bless { %args }, $class;
}

for my $attr (qw(tool stdout stderr exit_code clean)) {
    no strict 'refs';
    *$attr = sub { my $self = shift; $self->{$attr} = shift if @_; $self->{$attr} };
}

sub dir {
    my $self = shift;
    $self->{dir} = shift if @_;
    $self->{dir};
}

sub write_file {
    my($self, $file, @args) = @_;
    $self->dir->child($file)->spew(@args);
}

sub write_cpanfile {
    my($self, @args) = @_;
    $self->write_file(cpanfile => @args);
}

sub path {
    my($self, @args) = @_;
    my $path = $self->dir->child(@args);
    $path->parent->mkpath unless $path->parent->exists;
    $path;
}

sub snapshot {
    my $self = shift;
    Caravan::Test::Snapshot->load($self->dir->child("cpanfile.snapshot"));
}

# caravan's build logs for the last command (with own_home, or clean): each dist's, then the
# run's build.log (Caravan::Test::last_run_log)
sub build_log {
    my $self = shift;
    my $home = $self->{home} || ($self->{clean} && $self->dir->child(".state/caravan-home"))
      or die "build_log needs cli(own_home => 1) or cli(clean => 1)";
    my $log = Caravan::Test::last_run_log("$home");
    utf8::decode($log);
    $log;
}

# the last command's run directory, with its build.log and the dists' logs (undef if none)
sub run_dir {
    my $self = shift;
    my $home = $self->{home} || ($self->{clean} && $self->dir->child(".state/caravan-home"))
      or die "run_dir needs cli(own_home => 1) or cli(clean => 1)";
    my $run = Caravan::Test::last_run_dir("$home");
    $run && Path::Tiny->new($run);
}

sub clean_local {
    my $self = shift;
    $self->dir->child("local")->remove_tree({ safe => 0 });
}

# Isolated state: Carmel's repo / caravan's build cache, and cpanm's work dir. Shared by
# the test files of one run (tests/.tmp) for speed, or per test with TEST_CLEAN, as Carmel's
# own harness does.
sub _env {
    my $self = shift;
    my %env;
    my $state = $self->{clean} ? $self->dir->child(".state")->stringify : _shared_state($self->tool);
    $env{PERL_CARMEL_REPO} = "$state/carmel-repo";
    $env{CARAVAN_HOME}      = $self->{home} ? "$self->{home}" : "$state/caravan-home";
    $env{PERL_CPANM_HOME}  = "$state/cpanm-home";
    $env{CARAVAN_CACHE_DIR} = $self->{clean} ? "$state/cache" : ($ENV{CARAVAN_CACHE_DIR} || Caravan::Test::state_dir("cache"));
    $env{PERL5LIB}         = Caravan::Test::clean_perl5lib();
    # the compiler probe's answer is the run's shared one, also in a clean cache: the probe
    # compiles and links a test object (cc and ld, ~0.3 CPU-s), and its answer is keyed by
    # the perl, its mtime and the compiler, so a clean cache would only find the same
    # answer again. cli(clean => 1, cc_probe => 1) keeps it in the test's cache, to test it.
    # (empty: caravan's own cache dir, whatever the caller's environment has)
    $env{CARAVAN_TEST_CC_PROBE_DIR} = $self->{cc_probe} ? "" : Caravan::Test::state_dir("cache") if $self->{clean} || $self->{cc_probe};
    %env;
}

# The shared state dir, locked for the rest of the test file: exclusively by a file that
# removes artifacts from it, shared by the others.
my %LOCK;
sub _shared_state {
    my $tool = shift;
    my $dir = Caravan::Test::state_dir($tool);
    $LOCK{$tool} ||= do {
        open my $fh, '>>', "$dir.lock" or die "open $dir.lock: $!";
        flock $fh, $Caravan::Test::CLI::REMOVES_ARTIFACTS ? Fcntl::LOCK_EX() : Fcntl::LOCK_SH() or die "flock $dir.lock: $!";
        $fh;
    };
    $dir;
}

sub _system {
    my($self, @cmd) = @_;
    my %env = $self->_env;
    local @ENV{keys %env} = values %env;
    my $pushd = File::pushd::pushd $self->dir;
    my @capture = capture {
        system @cmd;
        my $code = $? == -1 ? 255 : ($? & 127) ? 128 + ($? & 127) : $? >> 8;
        $self->exit_code($code);
    };
    $self->stdout($capture[0]);
    $self->stderr($capture[1]);
}

sub run {
    my($self, @args) = @_;
    # the main CLI has no original to run instead: tests/caravan runs against caravan only
    my @tool = $self->tool eq 'caravan' ? (Caravan::Test::caravan_bin()) : Caravan::Test::tool_cmd($self->tool);
    $self->_system(@tool, @args);
}

sub run_in_dir {
    my($self, $dir, @args) = @_;
    local $self->{dir} = $self->dir->child($dir);
    $self->run(@args);
}

sub run_ok {
    my($self, @args) = @_;
    $self->run(@args);
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    is $self->exit_code, 0, $self->tool . " @args succeeded"
      or diag $self->stderr;
}

sub run_fails {
    my($self, @args) = @_;
    $self->run(@args);
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    isnt $self->exit_code, 0, $self->tool . " @args failed"
      or diag $self->stderr;
}

# Run an arbitrary command (not the tool) in the test dir, in the same isolated env.
sub cmd {
    my($self, @args) = @_;
    $self->_system(@args);
}

sub cmd_ok {
    my($self, @args) = @_;
    $self->cmd(@args);
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    is $self->exit_code, 0, "@args succeeded"
      or diag $self->stderr;
}

sub cmd_in_dir {
    my($self, $dir, @args) = @_;
    local $self->{dir} = $self->dir->child($dir);
    $self->cmd(@args);
}

sub run_any {
    my($self, @args) = @_;
    $self->_system(@args);
}

# Carmel's build repo: ->find($module, $requirement) returns an object with ->path, the
# artifact's directory (so a test can delete it), or undef.
sub repo {
    my $self = shift;
    Caravan::Test::Repo->new(cli => $self);
}

package Caravan::Test::Repo;
use strict;
use warnings;
use Path::Tiny ();

sub new { my($class, %args) = @_; bless { %args }, $class }

sub find {
    my($self, $module, $req) = @_;
    my $cli = $self->{cli};
    my %env = $cli->_env;
    local @ENV{keys %env} = values %env;
    my $pushd = File::pushd::pushd $cli->dir;

    my $path;
    if (Caravan::Test::is_caravan() || $cli->tool eq 'caravan') {
        # caravan's test hook: prints the build-cache dir of the newest build matching.
        chomp($path = `"@{[Caravan::Test::caravan_bin()]}" debug find-build "$module" "$req"`);
    } else {
        my @cmd = Caravan::Test::tool_cmd('carmel');
        my @inc = grep /^-I/, @cmd;
        local $ENV{CARAVAN_TEST_M} = $module;
        local $ENV{CARAVAN_TEST_R} = $req;
        open my $fh, "-|", $^X, @inc, "-MCarmel::Environment", "-e",
          'my $a = Carmel::Environment->new->repo->find($ENV{CARAVAN_TEST_M}, $ENV{CARAVAN_TEST_R}); print $a->path if $a'
          or die $!;
        $path = join '', <$fh>;
    }
    return unless defined $path && length $path;
    Caravan::Test::Artifact->new(path => Path::Tiny->new($path));
}

package Caravan::Test::Artifact;
sub new { my($class, %args) = @_; bless { %args }, $class }
sub path { $_[0]{path} }

1;
