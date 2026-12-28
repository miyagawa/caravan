# caravan: two dists that need different versions of one configure requirement
# (Module1 needs Builder 1, its dependency Module2 Builder 2) install into a lib that has
# Builder 1 already. cpm fails it: https://github.com/skaji/cpm/issues/269.
# From cpm's t/90_todo.t.
use strict;
use Test::More;
use version ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# Builder 2 calls pm_to_blib without an autosplit dir, which ExtUtils::Install before 2.06
# (perl 5.24's 2.04) dies of ("Can't create ''"): the build fails whatever caravan does. The
# version is that of the perl caravan builds with, the one on PATH.
my $eui = do {
    local $ENV{PERL5LIB};
    local $ENV{PERL5OPT};
    `perl -MExtUtils::Install -e 'print \$ExtUtils::Install::VERSION'`;
};

my $app = cli();
my $lib = $app->dir->child("lib");
$app->run("lib", "install", "-L", "lib", 'CPAN::Test::Dummy::Perl5::cpm::Builder@1');
SKIP: {
    skip "Builder 2 needs ExtUtils::Install 2.06 or later to build (this perl has $eui)", 3
      unless $eui && eval { version->parse($eui) >= version->parse("2.06") };
    $app->run("lib", "install", "-L", "lib", 'CPAN::Test::Dummy::Perl5::cpm::Module1');
    note $app->stderr;
    # cpm fails here; caravan installs it
    is $app->exit_code, 0;
    ok module_file($lib, "CPAN::Test::Dummy::Perl5::cpm::Module1");
    ok module_file($lib, "CPAN::Test::Dummy::Perl5::cpm::Module2");
}
# Builder 2 builds Module2 from the artifact repository; the lib keeps its Builder 1
is installed_version($lib, "CPAN-Test-Dummy-Perl5-cpm-Builder"), "1";

done_testing;
