# caravan: a dist that opts in to x_static_install is built without its Makefile.PL or
# Build.PL; CARAVAN_DISABLE=static (cpanm's --no-static-install) runs them. With -t a
# static build runs its tests too. From cpanminus's xt/static_install.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(own_home => 1);
my $dir = $app->dir;

# the dist's configure step in the build log (with -j 1, where the dists' lines don't interleave)
my $section = sub {
    my $dist = shift;
    my($s) = $app->build_log =~ /^(Configuring \Q$dist\E-[\d.]+\n.*?^-> (?:OK|FAIL))/ms;
    ok defined $s, "$dist's configure step is in the build log";
    $s // '';
};

{
    $app->run("lib", "install", "-v", "-L", "pi", 'Acme::Pi@3.14159265');
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^Distribution opts in x_static_install: 1$/m, "Acme::Pi opts in";
    unlike $app->build_log, qr/Running (Makefile|Build)\.PL/, "no Makefile.PL or Build.PL ran";
    like $app->build_log, qr/^Built blib statically$/m, "a static build";
    ok installed($dir->child("pi"))->{"Acme-Pi-3.14159265"}, "Acme-Pi is installed";
    ok module_file($dir->child("pi"), "Acme::Pi");
}

{
    local $ENV{CARAVAN_DISABLE} = "static";
    $app->run("lib", "install", "-v", "-j", "1", "-L", "ca", "Acme::CPANAuthors::Canadian");
    is $app->exit_code, 0 or diag $app->stderr;
    like $section->("Acme-CPANAuthors-Canadian"), qr/^Running Makefile\.PL$/m, "CARAVAN_DISABLE=static: its Makefile.PL runs";
    unlike $app->build_log, qr/Distribution opts in x_static_install/, "no dist is built statically";
    ok installed_version($dir->child("ca"), "Acme-CPANAuthors-Canadian"), "Acme-CPANAuthors-Canadian is installed";
    ok module_file($dir->child("ca"), "Acme::CPANAuthors::Canadian");
}

{
    my $dist = "CPAN-Test-Dummy-Perl5-StaticInstall";
    $app->run("lib", "install", "-v", "-j", "1", "-L", "si", "-t", "CPAN::Test::Dummy::Perl5::StaticInstall");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^Checking if you have TAP::Harness::Env /m, "a static build's tests need TAP::Harness::Env";
    like $app->build_log, qr/^Distribution opts in x_static_install: 1$/m, "it opts in";
    unlike $section->($dist), qr/Running (Makefile|Build)\.PL/, "no Makefile.PL or Build.PL ran";
    like $app->build_log, qr/^Building and testing \Q$dist\E-[\d.]+$/m, "its tests ran";
    ok installed_version($dir->child("si"), $dist), "$dist is installed";
}

done_testing;
