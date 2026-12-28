# caravan: caravan lib install -L DIR installs a dist with no META, leaves test requirements out
# unless -t, takes a version range dependency, an archive URL and a dist:PAUSE path, runs
# each dist's own make install with --use-install-command, and installs nothing for a core
# module. From cpm's xt/10_basic.t.
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $dir = $app->dir;

subtest no_meta => sub {
    $app->run("lib", "install", "-L", "nometa", "WWW::RobotRules::Extended");
    is $app->exit_code, 0 or diag $app->stderr;
    ok installed_version($dir->child("nometa"), "WWW-RobotRules-Extended"), "WWW-RobotRules-Extended is installed";
    ok module_file($dir->child("nometa"), "WWW::RobotRules::Extended");
};

subtest test => sub {
    # Test::Requires is only in Data-Section-Simple's test requirements
    $app->run("lib", "install", "-L", "notest", "Data::Section::Simple");
    is $app->exit_code, 0 or diag $app->stderr;
    ok installed_version($dir->child("notest"), "Data-Section-Simple"), "Data-Section-Simple is installed";
    ok !installed_version($dir->child("notest"), "Test-Requires"), "without -t, Test-Requires is not installed";
    unlike $app->build_log, qr/^(?:Fetching|Building|Configuring) .*Test-Requires-/m, "nor built";

    # -t, with a home of its own (cpm's runs each had one): -t tests only the dists it
    # builds, and the run above left Data-Section-Simple prebuilt
    my $t = cli(own_home => 1);
    my $lib = $t->dir->child("lib");
    $t->run("lib", "install", "-L", "lib", "ExtUtils::MakeMaker");   # no tests for ExtUtils-MakeMaker
    is $t->exit_code, 0 or diag $t->stderr;
    $t->run("lib", "install", "-L", "lib", "-t", "Data::Section::Simple");
    is $t->exit_code, 0 or diag $t->stderr;
    ok installed_version($lib, "Data-Section-Simple"), "Data-Section-Simple is installed";
    like $t->build_log, qr/^Building and testing Data-Section-Simple-/m, "its tests ran";
    like $t->build_log, qr/^Built Test-Requires-/m, "with Test-Requires built for them";
};

subtest range => sub {
    $app->run("lib", "install", "-L", "range", "CPAN::Test::Dummy::Perl5::Deps::VersionRange");
    is $app->exit_code, 0 or diag $app->stderr;
    ok installed_version($dir->child("range"), "CPAN-Test-Dummy-Perl5-Deps-VersionRange"), "CPAN-Test-Dummy-Perl5-Deps-VersionRange is installed";
    ok module_file($dir->child("range"), "CPAN::Test::Dummy::Perl5::Deps::VersionRange");
};

subtest http => sub {
    $app->run("lib", "install", "-L", "http", "https://cpan.metacpan.org/authors/id/L/LE/LEONT/ExtUtils-Config-0.008.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($dir->child("http"), "ExtUtils-Config"), "0.008";
    ok module_file($dir->child("http"), "ExtUtils::Config");
};

subtest distfile => sub {
    $app->run("lib", "install", "-L", "distfile", "dist:LEONT/ExtUtils-Config-0.008.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($dir->child("distfile"), "ExtUtils-Config"), "0.008";
    is installed($dir->child("distfile"))->{"ExtUtils-Config-0.008"}{pathname}, "L/LE/LEONT/ExtUtils-Config-0.008.tar.gz";
    ok module_file($dir->child("distfile"), "ExtUtils::Config");
};

subtest use_install_command => sub {
    $app->run("lib", "install", "-v", "-L", "uic", "--use-install-command", "ExtUtils::Config\@0.008");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($dir->child("uic"), "ExtUtils-Config"), "0.008";
    # the output of its make install; a copy of the build prints neither line
    like $app->build_log, qr{^Installing \S+/uic/lib/perl5/ExtUtils/Config\.pm$}m, "make install installed it";
    like $app->build_log, qr{^Appending installation info to \S+/uic/lib/perl5/\S+/perllocal\.pod$}m;
    ok -f $dir->child("uic/lib/perl5/$Config{archname}/perllocal.pod"), "make install wrote perllocal.pod";

    $app->run("lib", "install", "-v", "-L", "uic", "--use-install-command", "CPAN::Test::Dummy::Perl5::ModuleBuild\@0.001");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($dir->child("uic"), "CPAN-Test-Dummy-Perl5-ModuleBuild"), "0.001";
    like $app->build_log, qr{^Installing \S+/uic/lib/perl5/CPAN/Test/Dummy/Perl5/ModuleBuild\.pm$}m, "./Build install installed it";
    ok module_file($dir->child("uic"), "CPAN::Test::Dummy::Perl5::ModuleBuild");
};

subtest configure => sub {
    # https://github.com/Ovid/Test-Differences/issues/13
    # https://rt.cpan.org/Ticket/Display.html?id=119616
    $app->run("lib", "install", "-L", "configure", "Lingua::EN::Inflect\@1.900");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($dir->child("configure"), "Lingua-EN-Inflect"), "1.900";
};

subtest core => sub {
    $app->run("lib", "install", "-L", "core", "strict");
    is $app->exit_code, 0 or diag $app->stderr;
    is_deeply [ sort keys %{ installed($dir->child("core")) } ], [], "nothing to install";
};

done_testing;
