package Caravan::Test::Cpanm;
# Port of cpanminus's xt/Run.pm: run, run_L, last_build_log.
# Runs `caravan cpanm ...` or the real cpanm depending on CARAVAN_TEST_IMPL.
use strict;
use warnings;
use base qw(Exporter);
our @EXPORT = qw(run run_L last_build_log site_perl_required);

use Capture::Tiny qw(capture);
use Cwd ();
use File::Basename ();
use File::Path ();
use File::Spec;
use File::Temp ();
use Caravan::Test;

# Builds write into the dist dir (Makefile, MYMETA.*, blib, inc/; mymeta.t deletes
# META.yml; make_uninst.t runs `make distclean`), and test files running in parallel
# would build the same dir at once. So each test file runs from its own copy of the
# suite root: testdist/ copied, t/ and xt/ linked. Nothing under tests/cpanm changes.
# A test re-exec'd under the scratch perl (site_perl_required) keeps the copy it was
# started in, and removes it at exit instead.
our $COPY;
my $PID = $$;

sub _suite_copy {
    return unless -d "testdist" && -d "t";
    my $copy = $ENV{CARAVAN_TEST_TESTDIST_COPY};
    unless ($copy && $ENV{CARAVAN_TEST_IN_SCRATCH} && Cwd::abs_path(".") eq $copy) {
        my $suite = Cwd::abs_path(".");
        $copy = Cwd::abs_path(File::Temp::tempdir("caravan-cpanm-suite-XXXXXX", DIR => $ENV{CARAVAN_TEST_TMPDIR} || File::Spec->tmpdir));
        system("cp", "-Rp", "$suite/testdist", "$copy/testdist") == 0
          or die "copying $suite/testdist to $copy failed\n";
        for my $link (grep -e "$suite/$_", qw(t xt)) {
            symlink "$suite/$link", "$copy/$link" or die "symlink $copy/$link: $!\n";
        }
        $ENV{CARAVAN_TEST_TESTDIST_COPY} = $copy;
        chdir $copy or die "chdir $copy: $!\n";
    }
    $COPY = $copy;
}

END {
    if ($COPY && $$ == $PID && !$ENV{NO_CLEANUP}) {
        my $status = $?;
        chdir File::Spec->rootdir;
        File::Path::remove_tree($COPY, { safe => 0 });
        $? = $status;
    }
}

_suite_copy();

$ENV{PERL_CPANM_HOME} = Caravan::Test::tempdir();
# cpanm keeps its work dirs (and latest-build/build.log) in PERL_CPANM_HOME; caravan keeps
# them, and its build cache, in CARAVAN_HOME: the same dir, isolated per test file.
$ENV{CARAVAN_HOME} = $ENV{PERL_CPANM_HOME};
# downloads and the 02packages index are immutable/shared: one cache per test run
$ENV{CARAVAN_CACHE_DIR} ||= Caravan::Test::state_dir("cache");

sub site_perl_required { Caravan::Test::site_perl_required() }

sub run_L {
    run("-L", "$ENV{PERL_CPANM_HOME}/perl5", @_);
}

sub _installs_to_site {
    my @args = @_;
    for my $i (0..$#args) {
        return 0 if $args[$i] =~ /^(?:-L|-l|--local-lib(?:-contained)?)(?:=|$)/;
        return 0 if $args[$i] =~ /^(?:--showdeps|--info|--look|-V|--version|-h|--help|--self-upgrade)$/;
    }
    return 1;
}

# Set (local) to run cpanm with only the options given: no -q, and no --reinstall for the
# real cpanm, for a test of what each verbosity prints
our $AS_GIVEN;

sub run {
    my @args = @_;

    if (_installs_to_site(@args)) {
        my $scratch = eval { Caravan::Test::scratch_perl() };
        my $me = Cwd::abs_path($^X);
        unless ($ENV{CARAVAN_TEST_IN_SCRATCH} && $scratch && $me eq $scratch) {
            die "refusing to run cpanm @args: it would install into ${me}'s site lib. ",
                "Call site_perl_required() at the top of the test.\n";
        }
    }

    # caravan's cpanm alias takes only the options it translates (`caravan cpanm --help`): -n,
    # -q, and no --reinstall (each test file has a lib of its own)
    my(@mirrors, @notest, @flags);
    if (Caravan::Test::is_caravan()) {
        @notest = $ENV{TEST} ? () : ("-n");
        @flags = ("-q");
    } else {
        # use metacpan's mirror in the tests
        @mirrors = ('--mirror', 'http://cpan.metacpan.org/') unless grep /--mirror($|=)/, @args;
        @notest = $ENV{TEST} ? ("--no-notest") : ("--notest");
        @flags = ("--quiet", "--reinstall");
    }
    @flags = () if $AS_GIVEN;
    my @cmd = Caravan::Test::tool_cmd('cpanm', perl => $^X);

    local $ENV{PERL5LIB} = Caravan::Test::clean_perl5lib();
    # caravan finds perl on PATH in cpanm mode: make it the perl the test runs under.
    local $ENV{PATH} = File::Basename::dirname($^X) . ":$ENV{PATH}";

    my($stdout, $stderr, $exit) = capture {
        system(@cmd, @notest, @flags, @mirrors, @args);
    };
    ::diag($stderr) if $stderr and !$ENV{NODIAG};  # Some tests actually want stderr
    return wantarray ? ($stdout, $stderr, $exit) : $stdout;
}

sub last_build_log {
    # caravan's: the last run's logs in $CARAVAN_HOME/work (CARAVAN_HOME is PERL_CPANM_HOME here)
    return Caravan::Test::last_run_log($ENV{CARAVAN_HOME}) if Caravan::Test::is_caravan();
    open my $log, "<", "$ENV{PERL_CPANM_HOME}/latest-build/build.log" or return '';
    join '', <$log>;
}

1;
