# caravan: -t builds and runs the test requirements but keeps them out of the lib, for a
# built or a reused target; a project's local/ gets the test requirements with
# --with-test, and not a dependency's configure requirements. From cpm's
# t/39_final_install.t (its --final-install=all halves have no main-CLI form).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $installed = sub {
    my ($local, $path) = @_;
    -f "$local/lib/perl5/$path";
};

subtest direct_target => sub {
    my $app = cli(own_home => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "-t", "Data::Section::Simple");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $installed->($lib, "Data/Section/Simple.pm");
    ok !$installed->($lib, "Test/Requires.pm");
    like $app->build_log, qr/^Building and testing Data-Section-Simple-/m, "its tests ran"
      or diag $app->build_log;
};

subtest cpanfile => sub {
    my $app = cli();
    $app->write_cpanfile(<<'CF');
requires 'CPAN::Test::Dummy::Perl5::ModuleBuild', '== 0.001';
on test => sub {
    requires 'File::pushd';
};
CF
    # cpm installs a cpanfile's test requirements by default; caravan install --local, with --with-test
    $app->run("install", "--local", "--with-test");
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    ok $installed->($local, "CPAN/Test/Dummy/Perl5/ModuleBuild.pm");
    ok $installed->($local, "File/pushd.pm");
    ok !$installed->($local, "Module/Build.pm");
};

subtest prebuilt => sub {
    my $app = cli(own_home => 1);
    $app->run("lib", "install", "-L", "lib1", "-t", "Data::Section::Simple");
    is $app->exit_code, 0 or diag $app->stderr;

    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "-t", "Data::Section::Simple");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^Using prebuilt Data-Section-Simple-/m;
    ok $installed->($lib, "Data/Section/Simple.pm");
    ok !$installed->($lib, "Test/Requires.pm");
};

done_testing;
