package Bead::Test::Cpanm;
# Port of cpanminus's xt/Run.pm: run, run_L, last_build_log.
# Runs `bead cpanm ...` or the real cpanm depending on BEAD_TEST_IMPL.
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
use Bead::Test;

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
    my $copy = $ENV{BEAD_TEST_TESTDIST_COPY};
    unless ($copy && $ENV{BEAD_TEST_IN_SCRATCH} && Cwd::abs_path(".") eq $copy) {
        my $suite = Cwd::abs_path(".");
        $copy = Cwd::abs_path(File::Temp::tempdir("bead-cpanm-suite-XXXXXX", DIR => $ENV{BEAD_TEST_TMPDIR} || File::Spec->tmpdir));
        system("cp", "-Rp", "$suite/testdist", "$copy/testdist") == 0
          or die "copying $suite/testdist to $copy failed\n";
        for my $link (grep -e "$suite/$_", qw(t xt)) {
            symlink "$suite/$link", "$copy/$link" or die "symlink $copy/$link: $!\n";
        }
        $ENV{BEAD_TEST_TESTDIST_COPY} = $copy;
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

$ENV{PERL_CPANM_HOME} = Bead::Test::tempdir();
# bead keeps its work dirs (and latest-build/build.log) in PERL_CPANM_HOME in cpanm
# mode; its build cache goes to BEAD_HOME, isolated per test file like cpanm's home.
$ENV{BEAD_HOME} = $ENV{PERL_CPANM_HOME};
# downloads and the 02packages index are immutable/shared: one cache per test run
$ENV{BEAD_CACHE_DIR} ||= Bead::Test::state_dir("cache");

sub site_perl_required { Bead::Test::site_perl_required() }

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

sub run {
    my @args = @_;

    if (_installs_to_site(@args)) {
        my $scratch = eval { Bead::Test::scratch_perl() };
        my $me = Cwd::abs_path($^X);
        unless ($ENV{BEAD_TEST_IN_SCRATCH} && $scratch && $me eq $scratch) {
            die "refusing to run cpanm @args: it would install into ${me}'s site lib. ",
                "Call site_perl_required() at the top of the test.\n";
        }
    }

    # bead's cpanm alias takes only the options it translates (`bead cpanm --help`): -n,
    # -q, and no --reinstall (each test file has a lib of its own)
    my(@mirrors, @notest, @flags);
    if (Bead::Test::is_bead()) {
        @notest = $ENV{TEST} ? () : ("-n");
        @flags = ("-q");
    } else {
        # use metacpan's mirror in the tests
        @mirrors = ('--mirror', 'http://cpan.metacpan.org/') unless grep /--mirror($|=)/, @args;
        @notest = $ENV{TEST} ? ("--no-notest") : ("--notest");
        @flags = ("--quiet", "--reinstall");
    }
    my @cmd = Bead::Test::tool_cmd('cpanm', perl => $^X);

    local $ENV{PERL5LIB} = Bead::Test::clean_perl5lib();
    # bead finds perl on PATH in cpanm mode: make it the perl the test runs under.
    local $ENV{PATH} = File::Basename::dirname($^X) . ":$ENV{PATH}";

    my($stdout, $stderr, $exit) = capture {
        system(@cmd, @notest, @flags, @mirrors, @args);
    };
    ::diag($stderr) if $stderr and !$ENV{NODIAG};  # Some tests actually want stderr
    return wantarray ? ($stdout, $stderr, $exit) : $stdout;
}

sub last_build_log {
    # cpanm's, or the main CLI's (BEAD_HOME is PERL_CPANM_HOME here)
    my $file = -e "$ENV{PERL_CPANM_HOME}/latest-build/build.log" ? "$ENV{PERL_CPANM_HOME}/latest-build/build.log" : "$ENV{BEAD_HOME}/build.log";
    open my $log, "<", $file or return '';
    join '', <$log>;
}

1;
