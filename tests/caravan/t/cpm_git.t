# caravan: caravan lib install -L DIR git+https://...git[#REF] installs a dist from a Git
# repository, at its default branch or at a commit, next to a CPAN module; a repository or
# ref that isn't there fails. From cpm's xt/13_git.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $dir = $app->dir;
my $repo = "https://github.com/skaji/CPAN-Test-Dummy-Perl5-ModuleBuild.git";
my $dist = "CPAN-Test-Dummy-Perl5-ModuleBuild-0.001";

subtest git1 => sub {
    $app->run("lib", "install", "-L", "git1", "git+$repo");
    is $app->exit_code, 0 or diag $app->stderr;
    my $j = installed($dir->child("git1"))->{$dist};
    is $j && $j->{git}, $repo, "$dist is installed from the repository";
    like $j && $j->{git_rev}, qr/^[0-9a-f]{40}$/, "at a commit";
    ok module_file($dir->child("git1"), "CPAN::Test::Dummy::Perl5::ModuleBuild");
};

subtest git2 => sub {
    $app->run("lib", "install", "-L", "git2", "git+$repo#60fa42d", "App::FatPacker");
    is $app->exit_code, 0 or diag $app->stderr;
    my $j = installed($dir->child("git2"))->{$dist};
    is $j && $j->{git}, $repo, "$dist is installed from the repository";
    like $j && $j->{git_rev}, qr/^60fa42d[0-9a-f]{33}$/, "at the commit given";
    ok module_file($dir->child("git2"), "CPAN::Test::Dummy::Perl5::ModuleBuild");
    ok installed_version($dir->child("git2"), "App-FatPacker"), "and App-FatPacker from CPAN";
    ok module_file($dir->child("git2"), "App::FatPacker");
};

subtest fail => sub {
    local $ENV{GIT_TERMINAL_PROMPT} = 0;
    $app->run("lib", "install", "-L", "fail", "git+https://github.com/skaji/xxxxx.git");
    isnt $app->exit_code, 0, "a repository that isn't there fails";
    like $app->stderr, qr/Failed cloning git repository/;
    $app->run("lib", "install", "-L", "fail", "git+https://github.com/skaji/change-shebang.git#xxxxxx");
    isnt $app->exit_code, 0, "a ref that isn't there fails";
    like $app->stderr, qr/Failed to checkout 'xxxxxx'/;
    is_deeply installed($dir->child("fail")), {}, "nothing is installed";
};

done_testing;
