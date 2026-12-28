package Caravan::Test;
# Shared harness for the integration tests ported from cpanminus, Carton and Carmel.
#
# The same .t files run against caravan (CARAVAN_TEST_IMPL=caravan, the default) or against
# the original Perl tools (CARAVAN_TEST_IMPL=orig), so every assertion is checked against
# the behavior we are porting.
#
# Safety: nothing here ever installs into the perl running the tests or into the user's
# perl library paths. Installs go into temp dirs (-L, local/, Carmel repos), or into a
# throwaway "scratch perl" that the test suite owns (see site_perl_required).
use strict;
use warnings;
use Config;
use Cwd ();
use File::Basename ();
use File::Spec;
use File::Temp ();
use Test::More ();

our $ROOT = Cwd::abs_path(File::Spec->catdir(File::Basename::dirname(__FILE__), ('..') x 3));
our $TESTS = "$ROOT/tests";

# --- a clean environment -------------------------------------------------------------
#
# The tests don't depend on the caller's shell: settings for perl, the CPAN tools and caravan
# (PERL_CPANM_OPT=--notest, PERL5LIB, PERL_MM_OPT=INSTALL_BASE=..., CARAVAN_HOME,
# CARAVAN_MIRROR, ...), proxies and the selected plenv/perlbrew perl are dropped before any
# test runs. A test that wants one sets it itself. tests/bin/prove does the same before
# perl starts (PERL5OPT and PERL5LIB act on the perl running the tests); this covers a
# test file run with plain `prove`.
#
# Kept, as the harness's own inputs: CARAVAN_TEST_* (tests/README.md), CARAVAN_BIN, CARAVAN_GITHUB_TOKEN, and where
# perls are installed (PLENV_ROOT, PERLBREW_ROOT; old_perl looks there). PERL5LIB keeps
# only the harness's lib dirs (tests/lib, tests/.deps).
sub is_harness_lib { $_[0] =~ m{^\Q$TESTS\E/(?:lib|\.deps)(?:/|$)} }

sub clean_env {
    for my $k (keys %ENV) {
        next if $k =~ /^CARAVAN_TEST_/ || $k eq 'CARAVAN_BIN' || $k eq 'CARAVAN_GITHUB_TOKEN' || $k eq 'PLENV_ROOT' || $k eq 'PERLBREW_ROOT';
        if ($k eq 'PERL5LIB') {
            my $lib = join $Config{path_sep}, grep { is_harness_lib($_) } split /\Q$Config{path_sep}\E/, $ENV{$k};
            length $lib ? ($ENV{$k} = $lib) : delete $ENV{$k};
        } elsif ($k =~ /^(?:PERL|CARAVAN_)/ || $k =~ /^(?:https?|all|no)_proxy$/i || $k eq 'PLENV_VERSION') {
            delete $ENV{$k};
        }
    }
}
clean_env();

sub impl {
    my $impl = $ENV{CARAVAN_TEST_IMPL} || 'caravan';
    $impl =~ /^(caravan|orig)$/ or die "CARAVAN_TEST_IMPL must be 'caravan' or 'orig', not '$impl'\n";
    $impl;
}

sub is_caravan { impl() eq 'caravan' }

sub caravan_bin {
    return $ENV{CARAVAN_BIN} if $ENV{CARAVAN_BIN};
    for my $p ("$ROOT/target/release/caravan", "$ROOT/target/debug/caravan") {
        return $p if -x $p;
    }
    die "caravan binary not found: run `cargo build` or set CARAVAN_BIN\n";
}

sub which {
    my $name = shift;
    for my $dir (File::Spec->path) {
        my $p = "$dir/$name";
        return $p if -x $p && !-d _;
    }
    return;
}

# Command prefix that runs $tool (cpanm, carton or carmel) under the implementation tested.
sub tool_cmd {
    my($tool, %opt) = @_;
    my $perl = $opt{perl} || $^X;

    if (is_caravan()) {
        return (caravan_bin(), $tool);
    }

    my $env = "CARAVAN_TEST_" . uc($tool);   # CARAVAN_TEST_CPANM, _CARTON, _CARMEL, _CPM
    my $script = $ENV{$env};
    if (!$script && $tool eq 'cpanm') {
        my $dev = "$ENV{HOME}/dev/cpanminus/App-cpanminus/cpanm";   # fatpacked, the version these tests target
        $script = $dev if -e $dev;
    }
    $script ||= which($tool) or die "$tool not found: set $env\n";
    # the real tool's lib dirs (PERL5LIB is cleared): a checkout's lib/, and its deps
    my @lib = map "-I$_", grep length, split /\Q$Config{path_sep}\E/, $ENV{"${env}_LIB"} // '';
    return ($perl, @lib, $script);
}

# PERL5LIB for subprocesses: the harness's own lib dirs must not leak into the tool
# under test, or modules installed only for the test suite would look installed.
# The last run's directory under $home/work (or, given a log directory, CARAVAN_LOG_DIR's):
# the one whose build.log was written last. undef when there's none.
sub last_run_dir {
    my($home, %opt) = @_;
    my $dir = $opt{log_dir} || "$home/work";
    require Time::HiRes;
    opendir my $dh, $dir or return undef;
    my @runs = map { "$dir/$_" } grep { !/^\./ && -f "$dir/$_/build.log" } readdir $dh;
    my($run) = map { $_->[0] } sort { $b->[1] <=> $a->[1] } map { [ $_, (Time::HiRes::stat("$_/build.log"))[9] ] } @runs;
    $run;
}

# The last run's logs (last_run_dir): each dist's own log (Foo-1.0.log), by name, then the
# run's build.log. '' when there's none.
sub last_run_log {
    my $run = last_run_dir(@_);
    return '' unless $run;
    opendir my $rh, $run or return '';
    my @logs = ((map { "$run/$_" } sort grep { /\.log\z/ && $_ ne 'build.log' && -f "$run/$_" } readdir $rh), "$run/build.log");
    join '', map { open my $fh, '<', $_ or die "$_: $!"; local $/; scalar <$fh> } @logs;
}

sub clean_perl5lib {
    my $lib = shift // $ENV{PERL5LIB} // '';
    join $Config{path_sep}, grep { length && !m{\Q$TESTS\E/(?:lib|\.deps)} } split /\Q$Config{path_sep}\E/, $lib;
}

sub tempdir {
    my $base = $ENV{CARAVAN_TEST_TMPDIR} || File::Spec->tmpdir;
    my $dir = File::Temp::tempdir("caravan-test-XXXXXX", DIR => $base, CLEANUP => !$ENV{NO_CLEANUP});
    Cwd::abs_path($dir);
}

# The user's own distroprefs never reach a test: caravan reads only an empty CARAVAN_DISTROPREFS
# dir (and a test project's vendor/prefs) unless a test points it at its fixtures.
$ENV{CARAVAN_DISTROPREFS} = tempdir();

# A per-run state dir shared by test files (Carmel repo, caravan cache) unless TEST_CLEAN.
sub state_dir {
    my $name = shift;
    my $dir = "$TESTS/.tmp/$name";
    require File::Path;
    File::Path::make_path($dir);
    $dir;
}

# --- scratch perl -----------------------------------------------------------------
#
# cpanm tests that install without -L install into the perl's site lib. They only run
# under a throwaway perl owned by the test suite: CARAVAN_TEST_SCRATCH_PERL, or
# tests/.scratch-perl/bin/perl (made by tests/bin/build-scratch-perl). The test file re-execs
# itself under that perl so in-process checks (Module::Metadata etc.) see its site lib.
# Tests that configure one of cpanm's testdists whose Makefile.PL does `use
# inc::Module::Install` without shipping inc/ use it too: build-scratch-perl installs
# Module::Install there, and the perl the tests run under may not have it.
#
# With no scratch perl at all (CARAVAN_TEST_SCRATCH_PERL unset, no tests/.scratch-perl) the
# test is skipped, and tests/bin/prove reports how many were. One that is there but
# broken (doesn't run, site lib outside its root, no marker) fails the test instead, so a
# moved or half-built scratch perl can't hide the site-lib tests.

our $SCRATCH_HINT = "tests/bin/build-scratch-perl, or set CARAVAN_TEST_SCRATCH_PERL";

# The scratch perl's path, or undef when there is none at all. Dies if there is one but
# it can't be used.
sub scratch_perl {
    my $perl = $ENV{CARAVAN_TEST_SCRATCH_PERL};
    if (!defined $perl || $perl eq '') {
        return unless -e "$TESTS/.scratch-perl";
        $perl = "$TESTS/.scratch-perl/bin/perl";
    }
    die "scratch perl $perl doesn't exist or isn't executable ($SCRATCH_HINT)\n"
      unless -f $perl && -x _;
    $perl = Cwd::abs_path($perl);
    my $root = Cwd::abs_path(File::Basename::dirname(File::Basename::dirname($perl)));

    my $sitelib = do {
        local $ENV{PERL5LIB};
        local $ENV{PERL5OPT};
        open my $fh, '-|', $perl, '-MConfig', '-e', 'print $Config{installsitelib}'
          or die "scratch perl $perl doesn't run: $!\n";
        local $/;
        my $out = <$fh>;
        close $fh;
        die "scratch perl $perl doesn't run (`perl -MConfig` exited with status " . ($? >> 8) .
            "); rebuild it: rm -rf $root, then $SCRATCH_HINT\n" if $?;
        $out // '';
    };
    my $runner = Cwd::abs_path($^X);
    die "scratch perl $perl is the perl running the tests; refusing\n"
      if $runner eq $perl && !$ENV{CARAVAN_TEST_IN_SCRATCH};
    die "scratch perl's site lib ($sitelib) is outside its root ($root); refusing. " .
        "Moved since it was built? Rebuild it: rm -rf $root, then $SCRATCH_HINT\n"
      unless index($sitelib, "$root/") == 0;
    die "scratch perl root $root is not marked as a scratch perl (missing $root/.caravan-scratch)\n"
      unless -e "$root/.caravan-scratch";
    $perl;
}

# A perl older than 5.12, which every caravan command refuses: CARAVAN_TEST_OLD_PERL, or a 5.8 or
# 5.10 under plenv. Nothing is installed into it or built with it.
sub old_perl {
    return Cwd::abs_path($ENV{CARAVAN_TEST_OLD_PERL}) if $ENV{CARAVAN_TEST_OLD_PERL} && -x $ENV{CARAVAN_TEST_OLD_PERL};
    my $root = $ENV{PLENV_ROOT} || "$ENV{HOME}/.plenv";
    my($perl) = sort { $b cmp $a } grep -x, glob "$root/versions/5.{8,10}.*/bin/perl";
    $perl;
}

# Re-exec the test under the scratch perl, or skip it when there is none. NEED says why the
# test needs it, for the skip message: "installs into site_perl" by default.
sub site_perl_required {
    my $need = shift // "installs into site_perl";
    return if $ENV{CARAVAN_TEST_IN_SCRATCH};
    my $perl = eval { scratch_perl() };
    if (my $err = $@) {
        chomp $err;
        Test::More::plan(tests => 1);
        Test::More::fail("scratch perl is unusable: $err");
        exit 1;
    }
    if (!$perl) {
        my $why = "$need: needs a scratch perl ($SCRATCH_HINT)";
        if ($ENV{CARAVAN_TEST_REQUIRE_SCRATCH_PERL}) {
            Test::More::plan(tests => 1);
            Test::More::fail("CARAVAN_TEST_REQUIRE_SCRATCH_PERL is set, but there is no scratch perl: $why");
            exit 1;
        }
        # one file per skipped test, for tests/bin/prove's summary line
        if (my $dir = $ENV{CARAVAN_TEST_SCRATCH_SKIPS}) {
            (my $name = $0) =~ s{[^\w.-]+}{_}g;
            open my $fh, '>', "$dir/$name";
        }
        Test::More::plan(skip_all => $why);
    }
    local $ENV{CARAVAN_TEST_IN_SCRATCH} = 1;
    # exec skips END, where File::Temp would remove the distroprefs dir made above: the
    # re-exec'd test makes its own
    rmdir $ENV{CARAVAN_DISTROPREFS} if $ENV{CARAVAN_DISTROPREFS} && !$ENV{NO_CLEANUP};
    # tests run `perl` from PATH and expect the perl they run under
    local $ENV{PATH} = File::Basename::dirname($perl) . ":$ENV{PATH}";
    exec $perl, (map "-I$_", "$TESTS/lib", "$TESTS/.deps/lib/perl5"), $0, @ARGV;
    die "exec $perl: $!";
}

1;
