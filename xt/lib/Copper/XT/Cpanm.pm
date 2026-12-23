package Copper::XT::Cpanm;
# Port of cpanminus's xt/Run.pm: run, run_L, last_build_log.
# Runs `copper cpanm ...` or the real cpanm depending on COPPER_XT_IMPL.
use strict;
use warnings;
use base qw(Exporter);
our @EXPORT = qw(run run_L last_build_log site_perl_required);

use Capture::Tiny qw(capture);
use Cwd ();
use File::Basename ();
use Copper::XT;

delete $ENV{PERL_CPANM_OPT};
$ENV{PERL_CPANM_HOME} = Copper::XT::tempdir();
# copper keeps its work dirs (and latest-build/build.log) in PERL_CPANM_HOME in cpanm
# mode; its build cache goes to COPPER_HOME, isolated per test file like cpanm's home.
$ENV{COPPER_HOME} = $ENV{PERL_CPANM_HOME};
# downloads and the 02packages index are immutable/shared: one cache per test run
$ENV{COPPER_CACHE_DIR} ||= Copper::XT::state_dir("cache");

sub site_perl_required { Copper::XT::site_perl_required() }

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
        my $scratch = eval { Copper::XT::scratch_perl() };
        my $me = Cwd::abs_path($^X);
        unless ($ENV{COPPER_XT_IN_SCRATCH} && $scratch && $me eq $scratch) {
            die "refusing to run cpanm @args: it would install into ${me}'s site lib. ",
                "Call site_perl_required() at the top of the test.\n";
        }
    }

    # use metacpan's mirror in the tests
    my @mirrors;
    unless (grep /--mirror($|=)/, @args) {
        @mirrors = ('--mirror', 'http://cpan.metacpan.org/');
    }

    my @notest = $ENV{TEST} ? ("--no-notest") : ("--notest");
    my @cmd = Copper::XT::tool_cmd('cpanm', perl => $^X);

    local $ENV{PERL5LIB} = Copper::XT::clean_perl5lib();
    # copper finds perl on PATH in cpanm mode: make it the perl the test runs under.
    local $ENV{PATH} = File::Basename::dirname($^X) . ":$ENV{PATH}";

    my($stdout, $stderr, $exit) = capture {
        system(@cmd, @notest, "--quiet", "--reinstall", @mirrors, @args);
    };
    ::diag($stderr) if $stderr and !$ENV{NODIAG};  # Some tests actually want stderr
    return wantarray ? ($stdout, $stderr, $exit) : $stdout;
}

sub last_build_log {
    open my $log, "<", "$ENV{PERL_CPANM_HOME}/latest-build/build.log" or return '';
    join '', <$log>;
}

1;
